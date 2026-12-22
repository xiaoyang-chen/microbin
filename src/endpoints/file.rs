use std::collections::HashMap;
use std::fs::File;

use crate::args::ARGS;
use crate::pasta::{find_storage_path, parse_id, Pasta, PastaFile};
use crate::util::auth;
use crate::util::misc::{decrypt_file, remove_expired};
use crate::AppState;
use actix_multipart::Multipart;
use actix_web::http::header;
use actix_web::{get, post, web, Error, HttpRequest, HttpResponse};

fn selected_file(pasta: &Pasta, query: &HashMap<String, String>) -> Option<(PastaFile, bool)> {
    if let Some(fname) = query.get("fname") {
        if let Some(file) = &pasta.file {
            if file.name() == fname {
                return Some((file.clone(), true));
            }
        }
        if let Some(attachments) = &pasta.attachments {
            if let Some(file) = attachments.iter().find(|file| file.name() == fname) {
                return Some((file.clone(), false));
            }
        }
        return None;
    }

    pasta.file.clone().map(|file| (file, true))
}

#[post("/secure_file/{id}")]
pub async fn post_secure_file(
    data: web::Data<AppState>,
    id: web::Path<String>,
    payload: Multipart,
    query: web::Query<HashMap<String, String>>,
) -> Result<HttpResponse, Error> {
    let Some(id) = parse_id(id.as_str()) else {
        return Ok(HttpResponse::NotFound().finish());
    };

    let password = auth::password_from_multipart(payload).await?;

    let selected = {
        let mut pastas = data.pastas.lock().unwrap();
        remove_expired(&mut pastas);
        let Some(index) = pastas.iter().position(|pasta| pasta.id == id) else {
            return Ok(HttpResponse::NotFound().finish());
        };
        let pasta = pastas[index].clone();
        selected_file(&pasta, &query).map(|(file, is_primary)| (pasta, file, is_primary))
    };

    let Some((pasta, target_file, is_primary)) = selected else {
        return Ok(HttpResponse::NotFound().finish());
    };

    if !pasta.read_requires_password() {
        return Ok(HttpResponse::NotFound().finish());
    }
    if !auth::verify_read_password(&pasta, &password) {
        return Ok(HttpResponse::Unauthorized().finish());
    }

    let Some(encrypted_path) = find_storage_path(pasta.id, &target_file, true, is_primary) else {
        return Ok(HttpResponse::NotFound().finish());
    };
    let encrypted_file = File::open(&encrypted_path).map_err(|_| {
        actix_web::error::ErrorNotFound(crate::i18n::tr("File not found"))
    })?;
    let decrypted_data = decrypt_file(&password, &encrypted_file).map_err(|_| {
        actix_web::error::ErrorInternalServerError(crate::i18n::tr("Failed to decrypt file"))
    })?;

    let content_type = mime_guess::from_path(target_file.name())
        .first_or_octet_stream()
        .to_string();

    Ok(HttpResponse::Ok()
        .content_type(content_type)
        .append_header(("X-Content-Type-Options", "nosniff"))
        .append_header((
            "Content-Disposition",
            format!("attachment; filename=\"{}\"", target_file.name()),
        ))
        .body(decrypted_data))
}

#[get("/file/{id}")]
pub async fn get_file(
    request: HttpRequest,
    id: web::Path<String>,
    data: web::Data<AppState>,
    query: web::Query<HashMap<String, String>>,
) -> Result<HttpResponse, Error> {
    let Some(id) = parse_id(id.as_str()) else {
        return Ok(HttpResponse::NotFound().finish());
    };

    let selected = {
        let mut pastas = data.pastas.lock().unwrap();
        remove_expired(&mut pastas);
        let Some(index) = pastas.iter().position(|pasta| pasta.id == id) else {
            return Ok(HttpResponse::NotFound().finish());
        };
        let pasta = pastas[index].clone();
        selected_file(&pasta, &query).map(|(file, is_primary)| (pasta, file, is_primary))
    };

    let Some((pasta, target_file, is_primary)) = selected else {
        return Ok(HttpResponse::NotFound().finish());
    };

    if pasta.read_requires_password() {
        let query_string = request.query_string();
        let suffix = if query_string.is_empty() {
            String::new()
        } else {
            format!("?{}", query_string)
        };
        return Ok(HttpResponse::Found()
            .append_header((
                "Location",
                format!(
                    "{}/auth_file/{}{}",
                    ARGS.public_path_as_str(),
                    pasta.id_as_animals(),
                    suffix
                ),
            ))
            .finish());
    }

    let Some(file_path) = find_storage_path(pasta.id, &target_file, false, is_primary) else {
        return Ok(HttpResponse::NotFound().finish());
    };

    let file_response = actix_files::NamedFile::open(file_path)?;

    let preview_requested = query
        .get("preview")
        .map(|value| value == "true")
        .unwrap_or(false);
    let disposition = if preview_requested && target_file.is_safe_inline() {
        header::DispositionType::Inline
    } else {
        header::DispositionType::Attachment
    };

    let file_response = file_response.set_content_disposition(header::ContentDisposition {
        disposition,
        parameters: vec![header::DispositionParam::Filename(
            target_file.name().to_string(),
        )],
    });

    let mut response = file_response.into_response(&request);
    response.headers_mut().insert(
        header::HeaderName::from_static("x-content-type-options"),
        header::HeaderValue::from_static("nosniff"),
    );
    Ok(response)
}
