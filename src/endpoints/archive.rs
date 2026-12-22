use crate::args::ARGS;
use crate::pasta::{find_storage_path, parse_id, Pasta};
use crate::util::auth;
use crate::util::misc::{decrypt, decrypt_file, remove_expired};
use crate::AppState;
use actix_multipart::Multipart;
use actix_web::error::ErrorInternalServerError;
use actix_web::{get, post, web, Error, HttpResponse};
use bytes::Bytes;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::task::Poll;
use zip::write::SimpleFileOptions;

fn add_file_to_zip(
    zip: &mut zip::ZipWriter<File>,
    name: &str,
    path: &Path,
    password: Option<&str>,
    options: &SimpleFileOptions,
) -> Result<(), Error> {
    let mut file = File::open(path)?;
    zip.start_file(name, options.clone())
        .map_err(|error| ErrorInternalServerError(format!("create zip file fail: {error}")))?;

    match password {
        Some(password) => {
            let contents = decrypt_file(password, &file)
                .map_err(|_| ErrorInternalServerError("Failed to decrypt file"))?;
            zip.write_all(&contents)?;
        }
        None => {
            std::io::copy(&mut file, zip)?;
        }
    }

    Ok(())
}

fn build_zip(pasta: &Pasta, password: Option<&str>) -> Result<HttpResponse, Error> {
    let zip_file = tempfile::tempfile()?;
    let mut zip = zip::ZipWriter::new(zip_file);

    let options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .unix_permissions(0o755);

    if !pasta.content.is_empty() {
        let content = match password {
            Some(password) => decrypt(&pasta.content, password).map_err(|_| {
                ErrorInternalServerError(crate::i18n::tr("Failed to decrypt content"))
            })?,
            None => pasta.content.to_owned(),
        };
        let text_filename = format!("{}.txt", pasta.id_as_animals());
        zip.start_file(text_filename, options.clone())
            .map_err(|error| ErrorInternalServerError(format!("create zip file fail: {error}")))?;
        zip.write_all(content.as_bytes())
            .map_err(|error| ErrorInternalServerError(format!("write zip file fail: {error}")))?;
    }

    let encrypted = password.is_some();

    if let Some(file) = &pasta.file {
        if let Some(path) = find_storage_path(pasta.id, file, encrypted, true) {
            add_file_to_zip(&mut zip, file.name(), &path, password, &options)?;
        }
    }

    if let Some(attachments) = &pasta.attachments {
        for file in attachments {
            if let Some(path) = find_storage_path(pasta.id, file, encrypted, false) {
                add_file_to_zip(&mut zip, file.name(), &path, password, &options)?;
            }
        }
    }

    let mut zip_file = zip
        .finish()
        .map_err(|error| ErrorInternalServerError(format!("finish zip file fail: {error}")))?;
    zip_file.flush()?;
    zip_file.seek(SeekFrom::Start(0))?;

    let archive_name = format!("{}.zip", pasta.id_as_animals());
    let mut file = zip_file;
    let mut buffer = vec![0u8; 64 * 1024];
    let stream = futures::stream::poll_fn(move |_| match file.read(&mut buffer) {
        Ok(0) => Poll::Ready(None),
        Ok(size) => Poll::Ready(Some(Ok(Bytes::copy_from_slice(&buffer[..size])))),
        Err(error) => Poll::Ready(Some(Err(error))),
    });

    Ok(HttpResponse::Ok()
        .content_type("application/zip")
        .append_header((
            "Content-Disposition",
            format!("attachment; filename=\"{}\"", archive_name),
        ))
        .append_header(("X-Content-Type-Options", "nosniff"))
        .streaming(stream))
}

#[get("/archive/{id}")]
pub async fn get_archive(
    id: web::Path<String>,
    data: web::Data<AppState>,
) -> Result<HttpResponse, Error> {
    let Some(id) = parse_id(id.as_str()) else {
        return Ok(HttpResponse::NotFound().finish());
    };

    let pasta = {
        let mut pastas = data.pastas.lock().unwrap();
        remove_expired(&mut pastas);
        pastas.iter().find(|pasta| pasta.id == id).cloned()
    };

    let Some(pasta) = pasta else {
        return Ok(HttpResponse::NotFound().finish());
    };

    if pasta.read_requires_password() {
        return Ok(HttpResponse::Found()
            .append_header((
                "Location",
                format!(
                    "{}/auth_file/{}?to=archive",
                    ARGS.public_path_as_str(),
                    pasta.id_as_animals()
                ),
            ))
            .finish());
    }

    build_zip(&pasta, None)
}

#[post("/archive/{id}")]
pub async fn post_archive(
    id: web::Path<String>,
    data: web::Data<AppState>,
    payload: Multipart,
) -> Result<HttpResponse, Error> {
    let Some(id) = parse_id(id.as_str()) else {
        return Ok(HttpResponse::NotFound().finish());
    };
    let password = auth::password_from_multipart(payload).await?;

    let pasta = {
        let mut pastas = data.pastas.lock().unwrap();
        remove_expired(&mut pastas);
        pastas.iter().find(|pasta| pasta.id == id).cloned()
    };

    let Some(pasta) = pasta else {
        return Ok(HttpResponse::NotFound().finish());
    };

    if pasta.read_requires_password() {
        if !auth::verify_read_password(&pasta, &password) {
            return Ok(HttpResponse::Found()
                .append_header((
                    "Location",
                    format!(
                        "{}/auth_file/{}/incorrect?to=archive",
                        ARGS.public_path_as_str(),
                        pasta.id_as_animals()
                    ),
                ))
                .finish());
        }
        return build_zip(&pasta, Some(&password));
    }

    build_zip(&pasta, None)
}
