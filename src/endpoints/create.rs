use crate::args::{Args, DefaultPermissions, ARGS};
use crate::endpoints::errors::not_found_page;
use crate::i18n::filters;
use crate::pasta::{
    attachment_dir_for_write, find_attachment_dir, unique_file_name, Pasta, PastaFile, ReadAccess,
    WriteAccess,
};
use crate::util::animalnumbers::to_animal_names;
use crate::util::auth;
use crate::util::db::insert;
use crate::util::hashids::to_hashids;
use crate::util::misc::{encrypt, encrypt_file_to_temp, is_valid_url};
use crate::AppState;
use actix_multipart::Multipart;
use actix_web::cookie::Cookie;
use actix_web::error::{ErrorBadRequest, ErrorInternalServerError};
use actix_web::{get, web, Error, HttpResponse, Responder};
use askama::Template;
use bytes::BytesMut;
use bytesize::ByteSize;
use futures::TryStreamExt;
use log::warn;
use rand::Rng;
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use tempfile::NamedTempFile;

#[derive(Template)]
#[template(path = "index.html")]
struct IndexTemplate<'a> {
    args: &'a Args,
    status: String,
    default_permissions: DefaultPermissions,
    max_expiry_index: usize,
}

#[get("/")]
pub async fn index() -> impl Responder {
    HttpResponse::Ok().content_type("text/html; charset=utf-8").body(
        IndexTemplate {
            args: &ARGS,
            status: String::from(""),
            default_permissions: ARGS.default_permissions(),
            max_expiry_index: ARGS.max_expiry_index(),
        }
        .render()
        .unwrap(),
    )
}

#[get("/{status}")]
pub async fn index_with_status(param: web::Path<String>) -> HttpResponse {
    let status = param.into_inner();
    if status != "incorrect" {
        return not_found_page();
    }

    HttpResponse::Ok().content_type("text/html; charset=utf-8").body(
        IndexTemplate {
            args: &ARGS,
            status,
            default_permissions: ARGS.default_permissions(),
            max_expiry_index: ARGS.max_expiry_index(),
        }
        .render()
        .unwrap(),
    )
}

pub const EXPIRATION_OPTIONS: &[&str] = &[
    "1min",
    "10min",
    "1hour",
    "24hour",
    "3days",
    "1week",
    "1month",
    "6months",
    "1year",
    "2years",
    "4years",
    "8years",
    "16years",
    "never",
];

pub fn expiration_to_timestamp(expiration: &str, timenow: i64) -> i64 {
    match expiration {
        "1min" => timenow + 60,
        "10min" => timenow + 60 * 10,
        "1hour" => timenow + 60 * 60,
        "24hour" => timenow + 60 * 60 * 24,
        "3days" => timenow + 60 * 60 * 24 * 3,
        "1week" => timenow + 60 * 60 * 24 * 7,
        "1month" => timenow + 60 * 60 * 24 * 30,
        "6months" => timenow + 60 * 60 * 24 * 30 * 6,
        "1year" => timenow + 60 * 60 * 24 * 365,
        "2years" => timenow + 60 * 60 * 24 * 365 * 2,
        "4years" => timenow + 60 * 60 * 24 * 365 * 4,
        "8years" => timenow + 60 * 60 * 24 * 365 * 8,
        "16years" => timenow + 60 * 60 * 24 * 365 * 16,
        "never" => {
            if ARGS.eternal_pasta {
                0
            } else {
                timenow + 60 * 60 * 24 * 7
            }
        }
        _ => {
            log::error!("{}", "Unexpected expiration time!");
            timenow + 60 * 60 * 24 * 7
        }
    }
}

pub fn is_valid_expiration(expiration: &str, max_expiry: &str) -> bool {
    let Some(max_index) = EXPIRATION_OPTIONS.iter().position(|&x| x == max_expiry) else {
        return false;
    };
    let Some(current_index) = EXPIRATION_OPTIONS.iter().position(|&x| x == expiration) else {
        return false;
    };
    if expiration == "never" && !ARGS.eternal_pasta {
        return false;
    }
    current_index <= max_index
}

fn now_secs() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs() as i64,
        Err(_) => {
            log::error!("SystemTime before UNIX EPOCH!");
            0
        }
    }
}

struct ReservedId<'a> {
    data: &'a AppState,
    id: u64,
}

impl Drop for ReservedId<'_> {
    fn drop(&mut self) {
        if let Ok(mut reserved_ids) = self.data.reserved_ids.lock() {
            reserved_ids.remove(&self.id);
        }
    }
}

fn reserve_unique_id(data: &web::Data<AppState>) -> Result<u64, Error> {
    let mut rng = rand::thread_rng();
    for _ in 0..1024 {
        let candidate = rng.gen::<u32>() as u64;
        if candidate == 0 {
            continue;
        }

        let mut reserved_ids = data.reserved_ids.lock().unwrap();
        let pastas = data.pastas.lock().unwrap();
        if reserved_ids.contains(&candidate)
            || pastas.iter().any(|pasta| pasta.id == candidate)
            || find_attachment_dir(candidate).is_some()
        {
            continue;
        }
        reserved_ids.insert(candidate);
        return Ok(candidate);
    }

    Err(ErrorInternalServerError(crate::i18n::tr(
        "Failed to allocate a unique upload ID.",
    )))
}

struct StagedFile {
    file: PastaFile,
    temp: NamedTempFile,
}

struct PreparedFile {
    file: PastaFile,
    temp: NamedTempFile,
    stored_name: String,
}

pub async fn create(
    data: web::Data<AppState>,
    mut payload: Multipart,
) -> Result<HttpResponse, Error> {
    let timenow = now_secs();

    let mut new_pasta = Pasta {
        id: 0,
        content: String::from(""),
        file: None,
        extension: String::from(""),
        read_access: ReadAccess::Allow,
        write_access: WriteAccess::Allow,
        listed: true,
        read_key: None,
        write_key: None,
        editable: ARGS.editable,
        created: timenow,
        read_count: 0,
        burn_after_reads: 0,
        last_read: timenow,
        pasta_type: String::from("text"),
        expiration: expiration_to_timestamp(&ARGS.default_expiry, timenow),
        attachments: None,
    };

    let mut read_password = String::from("");
    let mut write_password = String::from("");
    let mut uploader_password = String::from("");
    let mut staged_files: Vec<StagedFile> = Vec::new();

    // 读取阶段还不知道最终 read_access，因此只按两种上限中的较大值限制暂存大小；
    // 所有字段解析完后再按最终权限检查严格上限。
    let staging_limit_mb = ARGS
        .max_file_size_encrypted_mb
        .max(ARGS.max_file_size_unencrypted_mb);
    let staging_limit = staging_limit_mb.saturating_mul(1024 * 1024);

    while let Some(mut field) = payload.try_next().await? {
        let field_name = match field.name() {
            Some(name) => name.to_string(),
            None => continue,
        };

        match field_name.as_str() {
            "uploader_password" => {
                uploader_password.push_str(&auth::multipart_field_to_string(field).await?);
            }
            "read_access" => {
                let value = auth::multipart_field_to_string(field).await?;
                new_pasta.read_access = ReadAccess::from_form(&value);
            }
            "read_password" => {
                read_password.push_str(&auth::multipart_field_to_string(field).await?);
            }
            "write_access" => {
                let value = auth::multipart_field_to_string(field).await?;
                new_pasta.write_access = WriteAccess::from_form(&value);
            }
            "write_password" => {
                write_password.push_str(&auth::multipart_field_to_string(field).await?);
            }
            "listed" => {
                let value = auth::multipart_field_to_string(field).await?;
                let value = value.trim().to_ascii_lowercase();
                new_pasta.listed = matches!(value.as_str(), "yes" | "on" | "true" | "1");
            }
            "expiration" => {
                let expiration_str = auth::multipart_field_to_string(field).await?;
                if !is_valid_expiration(&expiration_str, &ARGS.max_expiry) {
                    return Err(ErrorBadRequest(crate::i18n::tr(
                        "Expiration exceeds maximum allowed",
                    )));
                }
                new_pasta.expiration = expiration_to_timestamp(&expiration_str, timenow);
            }
            "burn_after" => {
                let value = auth::multipart_field_to_string(field).await?;
                let burn_after = match value.trim() {
                    "1" => 1,
                    "10" => 10,
                    "100" => 100,
                    "1000" => 1000,
                    "10000" => 10000,
                    "0" => 0,
                    _ => {
                        return Err(ErrorBadRequest(crate::i18n::tr(
                            "Invalid burn after value.",
                        )));
                    }
                };
                if !ARGS.enable_burn_after && burn_after != 0 {
                    return Err(ErrorBadRequest(crate::i18n::tr(
                        "Burn after reading is disabled by the administrator.",
                    )));
                }
                new_pasta.burn_after_reads = burn_after;
            }
            "content" => {
                let mut buf = BytesMut::new();
                while let Some(chunk) = field.try_next().await? {
                    buf.extend_from_slice(&chunk);
                }
                if !buf.is_empty() {
                    new_pasta.content = String::from_utf8(buf.to_vec()).map_err(|_| {
                        ErrorBadRequest(crate::i18n::tr("Invalid UTF-8 in content"))
                    })?;
                }
            }
            "syntax_highlight" => {
                new_pasta.extension = auth::multipart_field_to_string(field).await?;
            }
            "file" => {
                if ARGS.no_file_upload {
                    continue;
                }

                let path = field.content_disposition().and_then(|cd| cd.get_filename());
                let path = match path {
                    Some("") | None => continue,
                    Some(path) => path,
                };

                let mut file = match PastaFile::from_unsanitized(path) {
                    Ok(file) => file,
                    Err(error) => {
                        warn!("Unsafe file name: {error:?}");
                        continue;
                    }
                };

                let mut temp = NamedTempFile::new_in(ARGS.data_dir.as_str()).map_err(|error| {
                    ErrorInternalServerError(format!(
                        "Failed to create temporary upload file: {error}"
                    ))
                })?;
                let mut size = 0usize;
                while let Some(chunk) = field.try_next().await? {
                    size = size.saturating_add(chunk.len());
                    if size > staging_limit {
                        return Err(ErrorBadRequest(crate::i18n::tr(
                            "File exceeded size limit.",
                        )));
                    }
                    temp.as_file_mut().write_all(&chunk)?;
                }
                temp.as_file_mut().flush()?;
                temp.as_file().sync_all()?;

                file.size = ByteSize::b(size as u64);
                staged_files.push(StagedFile { file, temp });
            }
            _ => {
                log::error!("Unexpected multipart field:  {}", field_name);
            }
        }
    }

    if ARGS.readonly {
        let configured_password = ARGS
            .uploader_password
            .as_ref()
            .map(|value| value.trim())
            .filter(|value| !value.is_empty());
        match configured_password {
            Some(expected) => {
                if uploader_password.trim() != expected {
                    log::warn!(
                        "Uploader password mismatch. Input length: {}, Expected length: {}",
                        uploader_password.trim().len(),
                        expected.len()
                    );
                    return Ok(HttpResponse::Found()
                        .append_header((
                            "Location",
                            format!("{}/incorrect", ARGS.public_path_as_str()),
                        ))
                        .finish());
                }
            }
            None => {
                return Err(ErrorBadRequest(crate::i18n::tr(
                    "New uploads are disabled by the administrator.",
                )));
            }
        }
    }

    if !ARGS.enable_read_password && new_pasta.read_access == ReadAccess::Password {
        return Err(ErrorBadRequest(crate::i18n::tr(
            "The read password option is disabled by the administrator.",
        )));
    }

    if !ARGS.enable_write_password && new_pasta.write_access == WriteAccess::Password {
        return Err(ErrorBadRequest(crate::i18n::tr(
            "The write password option is disabled by the administrator.",
        )));
    }

    if !ARGS.enable_unlisted && !new_pasta.listed {
        return Err(ErrorBadRequest(crate::i18n::tr(
            "Unlisted uploads are disabled by the administrator.",
        )));
    }

    let read_protected = new_pasta.read_access == ReadAccess::Password;
    if read_protected && read_password.is_empty() {
        return Err(ErrorBadRequest(crate::i18n::tr(
            "Read permission requires a password.",
        )));
    }
    if new_pasta.write_access == WriteAccess::Password && write_password.is_empty() {
        return Err(ErrorBadRequest(crate::i18n::tr(
            "Write permission requires a password.",
        )));
    }

    let max_file_size_mb = if read_protected {
        ARGS.max_file_size_encrypted_mb
    } else {
        ARGS.max_file_size_unencrypted_mb
    };
    let max_file_size_bytes = max_file_size_mb.saturating_mul(1024 * 1024) as u64;
    if staged_files
        .iter()
        .any(|staged| staged.file.size.as_u64() > max_file_size_bytes)
    {
        return Err(ErrorBadRequest(crate::i18n::tr(
            "File exceeded size limit.",
        )));
    }

    new_pasta.pasta_type = if !new_pasta.content.is_empty() && is_valid_url(&new_pasta.content) {
        String::from("url")
    } else {
        String::from("text")
    };

    let id = reserve_unique_id(&data)?;
    let _reservation = ReservedId {
        data: data.get_ref(),
        id,
    };
    new_pasta.id = id;

    if read_protected {
        new_pasta.read_key = Some(auth::permission_key(id, &read_password));
    }
    if new_pasta.write_access == WriteAccess::Password {
        new_pasta.write_key = Some(auth::permission_key(id, &write_password));
    }

    if read_protected && !new_pasta.content.is_empty() {
        new_pasta.content = encrypt(&new_pasta.content, &read_password);
    }

    let attachment_dir = attachment_dir_for_write(id);
    let mut used_names = HashSet::new();
    let mut prepared_files: Vec<PreparedFile> = Vec::with_capacity(staged_files.len());

    for StagedFile {
        file,
        temp: plain_temp,
    } in staged_files
    {
        let logical_name = unique_file_name(file.name(), &used_names);
        used_names.insert(logical_name.clone());
        let stored_name = if read_protected {
            format!("{}.enc", logical_name)
        } else {
            logical_name.clone()
        };
        let size = file.size;

        let temp = if read_protected {
            let encrypted = encrypt_file_to_temp(
                &read_password,
                plain_temp.path(),
                Path::new(ARGS.data_dir.as_str()),
            )
            .map_err(|error| {
                ErrorInternalServerError(format!("Failed to encrypt file: {error}"))
            })?;
            drop(plain_temp);
            encrypted
        } else {
            plain_temp
        };

        prepared_files.push(PreparedFile {
            file: PastaFile {
                name: logical_name,
                size,
            },
            temp,
            stored_name,
        });
    }

    let files: Vec<PastaFile> = prepared_files.iter().map(|item| item.file.clone()).collect();

    {
        let mut reserved_ids = data.reserved_ids.lock().unwrap();
        let mut pastas = data.pastas.lock().unwrap();

        if pastas.iter().any(|pasta| pasta.id == id) {
            return Err(ErrorInternalServerError(crate::i18n::tr(
                "Failed to allocate a unique upload ID.",
            )));
        }

        if !prepared_files.is_empty() {
            fs::create_dir_all(&attachment_dir).map_err(|error| {
                ErrorInternalServerError(format!(
                    "Failed to create attachment directory: {error}"
                ))
            })?;

            for item in prepared_files {
                let target = attachment_dir.join(&item.stored_name);
                if target.exists() {
                    let _ = fs::remove_dir_all(&attachment_dir);
                    return Err(ErrorInternalServerError(crate::i18n::tr(
                        "Attachment path collision.",
                    )));
                }
                if let Err(error) = item.temp.persist(&target) {
                    log::error!("Failed to persist attachment: {}", error.error);
                    let _ = fs::remove_dir_all(&attachment_dir);
                    return Err(ErrorInternalServerError(crate::i18n::tr(
                        "Failed to save uploaded file.",
                    )));
                }
            }
        }

        new_pasta.file = files.first().cloned();
        new_pasta.attachments = if files.len() > 1 {
            Some(files[1..].to_vec())
        } else {
            None
        };

        pastas.push(new_pasta);
        insert(Some(&pastas), pastas.last());
        reserved_ids.remove(&id);
    }

    let slug = if ARGS.hash_ids {
        to_hashids(id)
    } else {
        to_animal_names(id)
    };

    if read_protected {
        Ok(HttpResponse::Found()
            .append_header((
                "Location",
                format!(
                    "{}/auth/{}/success?saved=1",
                    ARGS.public_path_as_str(),
                    slug
                ),
            ))
            .finish())
    } else {
        let expiry = now_secs() + 15;
        let mut token_bytes = [0u8; 16];
        rand::thread_rng().fill(&mut token_bytes);
        let token: String = token_bytes
            .iter()
            .map(|byte| format!("{:02x}", byte))
            .collect();
        data.owner_tokens
            .lock()
            .unwrap()
            .insert(token.clone(), crate::OwnerToken { id, expiry });

        Ok(HttpResponse::Found()
            .append_header((
                "Location",
                format!("{}/uploaded/{}?saved=1", ARGS.public_path_as_str(), slug),
            ))
            .cookie(
                Cookie::build("owner_token", token)
                    .path("/")
                    .max_age(actix_web::cookie::time::Duration::seconds(15))
                    .finish(),
            )
            .finish())
    }
}
