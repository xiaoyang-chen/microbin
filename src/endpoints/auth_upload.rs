use crate::args::{Args, ARGS};
use crate::endpoints::errors::not_found_page;
use crate::i18n::filters;
use crate::pasta::{parse_id, Pasta};
use crate::util::misc::remove_expired;
use crate::AppState;
use actix_web::{get, web, HttpRequest, HttpResponse};
use askama::Template;

#[derive(Template)]
#[template(path = "auth_upload.html")]
struct AuthPasta<'a> {
    args: &'a Args,
    id: String,
    status: String,
    permission: String,
    path: String,
    query: String,
}

fn saved_query(request: &HttpRequest) -> String {
    if request
        .query_string()
        .split('&')
        .any(|pair| pair == "saved=1")
    {
        String::from("?saved=1")
    } else {
        String::new()
    }
}

fn render_auth(
    id: String,
    status: String,
    permission: &str,
    path: &str,
    query: String,
) -> HttpResponse {
    HttpResponse::Ok().content_type("text/html; charset=utf-8").body(
        AuthPasta {
            args: &ARGS,
            id,
            status,
            permission: permission.to_string(),
            path: path.to_string(),
            query,
        }
        .render()
        .unwrap(),
    )
}

fn upload_exists(pastas: &[Pasta], public_id: &str) -> bool {
    parse_id(public_id).map_or(false, |id| pastas.iter().any(|pasta| pasta.id == id))
}

#[get("/auth/{id}")]
pub async fn auth_upload(
    data: web::Data<AppState>,
    id: web::Path<String>,
    request: HttpRequest,
) -> HttpResponse {
    let id = id.into_inner();
    let mut pastas = data.pastas.lock().unwrap();
    remove_expired(&mut pastas);
    if !upload_exists(&pastas, &id) {
        return not_found_page();
    }
    render_auth(
        id,
        String::from(""),
        "read",
        "uploaded",
        saved_query(&request),
    )
}

#[get("/auth/{id}/{status}")]
pub async fn auth_upload_with_status(
    data: web::Data<AppState>,
    param: web::Path<(String, String)>,
    request: HttpRequest,
) -> HttpResponse {
    let (id, status) = param.into_inner();
    let mut pastas = data.pastas.lock().unwrap();
    remove_expired(&mut pastas);
    if !upload_exists(&pastas, &id) {
        return not_found_page();
    }
    render_auth(id, status, "read", "uploaded", saved_query(&request))
}

#[get("/auth_raw/{id}")]
pub async fn auth_raw_pasta(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    let id = id.into_inner();
    let mut pastas = data.pastas.lock().unwrap();
    remove_expired(&mut pastas);
    if !upload_exists(&pastas, &id) {
        return not_found_page();
    }
    render_auth(id, String::from(""), "read", "raw", String::new())
}

#[get("/auth_raw/{id}/{status}")]
pub async fn auth_raw_pasta_with_status(
    data: web::Data<AppState>,
    param: web::Path<(String, String)>,
) -> HttpResponse {
    let (id, status) = param.into_inner();
    let mut pastas = data.pastas.lock().unwrap();
    remove_expired(&mut pastas);
    if !upload_exists(&pastas, &id) {
        return not_found_page();
    }
    render_auth(id, status, "read", "raw", String::new())
}

#[get("/auth_url/{id}")]
pub async fn auth_url(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    let id = id.into_inner();
    let mut pastas = data.pastas.lock().unwrap();
    remove_expired(&mut pastas);
    if !upload_exists(&pastas, &id) {
        return not_found_page();
    }
    render_auth(id, String::from(""), "read", "url", String::new())
}

#[get("/auth_url/{id}/{status}")]
pub async fn auth_url_with_status(
    data: web::Data<AppState>,
    param: web::Path<(String, String)>,
) -> HttpResponse {
    let (id, status) = param.into_inner();
    let mut pastas = data.pastas.lock().unwrap();
    remove_expired(&mut pastas);
    if !upload_exists(&pastas, &id) {
        return not_found_page();
    }
    render_auth(id, status, "read", "url", String::new())
}

#[get("/auth_edit_private/{id}")]
pub async fn auth_edit_private(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    let id = id.into_inner();
    let mut pastas = data.pastas.lock().unwrap();
    remove_expired(&mut pastas);
    if !upload_exists(&pastas, &id) {
        return not_found_page();
    }
    render_auth(id, String::from(""), "read", "edit_private", String::new())
}

#[get("/auth_edit_private/{id}/{status}")]
pub async fn auth_edit_private_with_status(
    data: web::Data<AppState>,
    param: web::Path<(String, String)>,
) -> HttpResponse {
    let (id, status) = param.into_inner();
    let mut pastas = data.pastas.lock().unwrap();
    remove_expired(&mut pastas);
    if !upload_exists(&pastas, &id) {
        return not_found_page();
    }
    render_auth(id, status, "read", "edit_private", String::new())
}

fn auth_file_page(
    data: web::Data<AppState>,
    id: String,
    status: String,
    query: &str,
) -> HttpResponse {
    let mut pastas = data.pastas.lock().unwrap();
    remove_expired(&mut pastas);
    if !upload_exists(&pastas, &id) {
        return not_found_page();
    }

    let to_archive = query.split('&').any(|pair| pair == "to=archive");
    let query = if query.is_empty() {
        String::new()
    } else {
        format!("?{}", query)
    };

    render_auth(
        id,
        status,
        "read",
        if to_archive { "archive" } else { "secure_file" },
        query,
    )
}

#[get("/auth_file/{id}")]
pub async fn auth_file(
    data: web::Data<AppState>,
    id: web::Path<String>,
    request: HttpRequest,
) -> HttpResponse {
    auth_file_page(
        data,
        id.into_inner(),
        String::from(""),
        request.query_string(),
    )
}

#[get("/auth_file/{id}/{status}")]
pub async fn auth_file_with_status(
    data: web::Data<AppState>,
    param: web::Path<(String, String)>,
    request: HttpRequest,
) -> HttpResponse {
    let (id, status) = param.into_inner();
    auth_file_page(data, id, status, request.query_string())
}

#[get("/auth_remove_private/{id}")]
pub async fn auth_remove_private(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    let id = id.into_inner();
    let mut pastas = data.pastas.lock().unwrap();
    remove_expired(&mut pastas);
    if !upload_exists(&pastas, &id) {
        return not_found_page();
    }
    render_auth(id, String::from(""), "write", "remove", String::new())
}

#[get("/auth_remove_private/{id}/{status}")]
pub async fn auth_remove_private_with_status(
    data: web::Data<AppState>,
    param: web::Path<(String, String)>,
) -> HttpResponse {
    let (id, status) = param.into_inner();
    let mut pastas = data.pastas.lock().unwrap();
    remove_expired(&mut pastas);
    if !upload_exists(&pastas, &id) {
        return not_found_page();
    }
    render_auth(id, status, "write", "remove", String::new())
}
