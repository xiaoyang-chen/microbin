use crate::args::{Args, ARGS};
use crate::endpoints::errors::not_found_page;
use crate::i18n::filters;
use crate::pasta::{parse_id, Pasta};
use crate::util::auth;
use crate::util::db::update;
use crate::util::misc::remove_expired;
use crate::AppState;
use actix_multipart::Multipart;
use actix_web::{get, post, web, Error, HttpRequest, HttpResponse};
use askama::Template;
use magic_crypt::{new_magic_crypt, MagicCryptTrait};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Template)]
#[template(path = "upload.html", escape = "none")]
struct PastaTemplate<'a> {
    pasta: &'a Pasta,
    args: &'a Args,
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

fn pastaresponse(
    data: web::Data<AppState>,
    id: web::Path<String>,
    password: String,
    skip_increment: bool,
    saved: bool,
) -> HttpResponse {
    let Some(id) = parse_id(id.as_str()) else {
        return not_found_page();
    };

    let mut pastas = data.pastas.lock().unwrap();

    remove_expired(&mut pastas);

    let Some(index) = pastas.iter().position(|pasta| pasta.id == id) else {
        return not_found_page();
    };

    if pastas[index].read_requires_password() && password.is_empty() {
        let saved_query = if saved { "?saved=1" } else { "" };
        return HttpResponse::Found()
            .append_header((
                "Location",
                format!(
                    "{}/auth/{}{}",
                    ARGS.public_path_as_str(),
                    pastas[index].id_as_animals(),
                    saved_query
                ),
            ))
            .finish();
    }

    if pastas[index].read_requires_password()
        && !auth::verify_read_password(&pastas[index], &password)
    {
        let saved_query = if saved { "?saved=1" } else { "" };
        return HttpResponse::Found()
            .append_header((
                "Location",
                format!(
                    "{}/auth/{}/incorrect{}",
                    ARGS.public_path_as_str(),
                    pastas[index].id_as_animals(),
                    saved_query
                ),
            ))
            .finish();
    }

    let original_content = pastas[index].content.to_owned();
    if pastas[index].read_requires_password() && !original_content.is_empty() {
        if let Ok(plain) = decrypt(&original_content, &password) {
            pastas[index].content.replace_range(.., plain.as_str());
        }
    }

    let response = HttpResponse::Ok().content_type("text/html; charset=utf-8").body(
        PastaTemplate {
            pasta: &pastas[index],
            args: &ARGS,
        }
        .render()
        .unwrap(),
    );

    if pastas[index].content != original_content {
        pastas[index].content = original_content;
    }

    if !skip_increment {
        pastas[index].read_count += 1;
    }
    pastas[index].last_read = now_secs();
    update(Some(&pastas), Some(&pastas[index]));

    response
}

#[post("/uploaded/{id}")]
pub async fn postpasta(
    data: web::Data<AppState>,
    id: web::Path<String>,
    request: HttpRequest,
    payload: Multipart,
) -> Result<HttpResponse, Error> {
    let password = auth::password_from_multipart(payload).await?;
    let saved = request
        .query_string()
        .split('&')
        .any(|pair| pair == "saved=1");
    Ok(pastaresponse(data, id, password, false, saved))
}

#[post("/p/{id}")]
pub async fn postshortpasta(
    data: web::Data<AppState>,
    id: web::Path<String>,
    payload: Multipart,
) -> Result<HttpResponse, Error> {
    let password = auth::password_from_multipart(payload).await?;
    Ok(pastaresponse(data, id, password, false, false))
}

#[get("/uploaded/{id}")]
pub async fn getpasta(
    data: web::Data<AppState>,
    id: web::Path<String>,
    req: HttpRequest,
) -> HttpResponse {
    let mut skip_increment = false;

    if let (Some(cookie), Some(parsed_id)) = (req.cookie("owner_token"), parse_id(id.as_str())) {
        if verify_owner_token(data.get_ref(), cookie.value(), parsed_id) {
            skip_increment = true;
        }
    }

    pastaresponse(data, id, String::from(""), skip_increment, false)
}

fn verify_owner_token(data: &AppState, token: &str, id: u64) -> bool {
    let timenow = now_secs();
    let mut tokens = data.owner_tokens.lock().unwrap();
    tokens.retain(|_, entry| entry.expiry > timenow);
    matches!(tokens.get(token), Some(entry) if entry.id == id && entry.expiry > timenow)
}

#[get("/p/{id}")]
pub async fn getshortpasta(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    pastaresponse(data, id, String::from(""), false, false)
}

fn urlresponse(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    let Some(id) = parse_id(id.as_str()) else {
        return not_found_page();
    };

    let mut pastas = data.pastas.lock().unwrap();

    remove_expired(&mut pastas);

    let Some(index) = pastas.iter().position(|pasta| pasta.id == id) else {
        return not_found_page();
    };

    if pastas[index].read_requires_password() {
        return HttpResponse::Found()
            .append_header((
                "Location",
                format!(
                    "{}/auth_url/{}",
                    ARGS.public_path_as_str(),
                    pastas[index].id_as_animals()
                ),
            ))
            .finish();
    }

    if pastas[index].pasta_type != "url" {
        return not_found_page();
    }

    pastas[index].read_count += 1;
    pastas[index].last_read = now_secs();
    update(Some(&pastas), Some(&pastas[index]));

    let target = pastas[index].content.to_owned();
    HttpResponse::Found()
        .append_header(("Location", target))
        .finish()
}

#[get("/url/{id}")]
pub async fn redirecturl(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    urlresponse(data, id)
}

#[get("/u/{id}")]
pub async fn shortredirecturl(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    urlresponse(data, id)
}

#[post("/url/{id}")]
pub async fn postredirecturl(
    data: web::Data<AppState>,
    id: web::Path<String>,
    payload: Multipart,
) -> Result<HttpResponse, Error> {
    let Some(id) = parse_id(id.as_str()) else {
        return Ok(not_found_page());
    };
    let password = auth::password_from_multipart(payload).await?;

    let mut pastas = data.pastas.lock().unwrap();

    remove_expired(&mut pastas);

    let Some(index) = pastas.iter().position(|pasta| pasta.id == id) else {
        return Ok(not_found_page());
    };

    if pastas[index].read_requires_password()
        && !auth::verify_read_password(&pastas[index], &password)
    {
        return Ok(HttpResponse::Found()
            .append_header((
                "Location",
                format!(
                    "{}/auth_url/{}/incorrect",
                    ARGS.public_path_as_str(),
                    pastas[index].id_as_animals()
                ),
            ))
            .finish());
    }

    if pastas[index].pasta_type != "url" {
        return Ok(not_found_page());
    }

    let mut target = pastas[index].content.to_owned();
    if pastas[index].read_requires_password() && !target.is_empty() {
        match decrypt(&target, &password) {
            Ok(plain) => target = plain,
            Err(_) => {
                return Ok(HttpResponse::Found()
                    .append_header((
                        "Location",
                        format!(
                            "{}/auth_url/{}/incorrect",
                            ARGS.public_path_as_str(),
                            pastas[index].id_as_animals()
                        ),
                    ))
                    .finish());
            }
        }
    }

    pastas[index].read_count += 1;
    pastas[index].last_read = now_secs();
    update(Some(&pastas), Some(&pastas[index]));

    Ok(HttpResponse::Found()
        .append_header(("Location", target))
        .finish())
}

#[get("/raw/{id}")]
pub async fn getrawpasta(
    data: web::Data<AppState>,
    id: web::Path<String>,
) -> Result<HttpResponse, Error> {
    let Some(id) = parse_id(id.as_str()) else {
        return Ok(HttpResponse::NotFound()
            .content_type("text/html; charset=utf-8")
            .body(String::from("Upload not found! :-(")));
    };

    let mut pastas = data.pastas.lock().unwrap();

    remove_expired(&mut pastas);

    let Some(index) = pastas.iter().position(|pasta| pasta.id == id) else {
        return Ok(HttpResponse::NotFound()
            .content_type("text/html; charset=utf-8")
            .body(String::from("Upload not found! :-(")));
    };

    if pastas[index].read_requires_password() {
        return Ok(HttpResponse::Found()
            .append_header((
                "Location",
                format!(
                    "{}/auth_raw/{}",
                    ARGS.public_path_as_str(),
                    pastas[index].id_as_animals()
                ),
            ))
            .finish());
    }

    pastas[index].read_count += 1;
    pastas[index].last_read = now_secs();
    update(Some(&pastas), Some(&pastas[index]));

    Ok(HttpResponse::Ok()
        .content_type("text/plain; charset=utf-8")
        .body(pastas[index].content.to_owned()))
}

#[post("/raw/{id}")]
pub async fn postrawpasta(
    data: web::Data<AppState>,
    id: web::Path<String>,
    payload: Multipart,
) -> Result<HttpResponse, Error> {
    let Some(id) = parse_id(id.as_str()) else {
        return Ok(HttpResponse::NotFound()
            .content_type("text/html; charset=utf-8")
            .body(String::from("Upload not found! :-(")));
    };
    let password = auth::password_from_multipart(payload).await?;

    let mut pastas = data.pastas.lock().unwrap();

    remove_expired(&mut pastas);

    let Some(index) = pastas.iter().position(|pasta| pasta.id == id) else {
        return Ok(HttpResponse::NotFound()
            .content_type("text/html; charset=utf-8")
            .body(String::from("Upload not found! :-(")));
    };

    if pastas[index].read_requires_password() && password.is_empty() {
        return Ok(HttpResponse::Found()
            .append_header((
                "Location",
                format!(
                    "{}/auth_raw/{}",
                    ARGS.public_path_as_str(),
                    pastas[index].id_as_animals()
                ),
            ))
            .finish());
    }

    if pastas[index].read_requires_password()
        && !auth::verify_read_password(&pastas[index], &password)
    {
        return Ok(HttpResponse::Found()
            .append_header((
                "Location",
                format!(
                    "{}/auth_raw/{}/incorrect",
                    ARGS.public_path_as_str(),
                    pastas[index].id_as_animals()
                ),
            ))
            .finish());
    }

    let content = if pastas[index].read_requires_password() && !pastas[index].content.is_empty() {
        decrypt(&pastas[index].content, &password).map_err(|_| {
            actix_web::error::ErrorInternalServerError(crate::i18n::tr(
                "Failed to decrypt content",
            ))
        })?
    } else {
        pastas[index].content.to_owned()
    };

    pastas[index].read_count += 1;
    pastas[index].last_read = now_secs();
    update(Some(&pastas), Some(&pastas[index]));

    Ok(HttpResponse::Ok()
        .content_type("text/plain; charset=utf-8")
        .body(content))
}

fn decrypt(text_str: &str, key_str: &str) -> Result<String, magic_crypt::MagicCryptError> {
    let mc = new_magic_crypt!(key_str, 256);

    mc.decrypt_base64_to_string(text_str)
}
