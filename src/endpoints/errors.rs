use actix_web::{Error, HttpResponse};
use askama::Template;
use crate::i18n::filters;

use crate::args::{Args, ARGS};

#[derive(Template)]
#[template(path = "error.html")]
pub struct ErrorTemplate<'a> {
    pub args: &'a Args,
}

pub fn not_found_page() -> HttpResponse {
    HttpResponse::NotFound()
        .content_type("text/html; charset=utf-8")
        .body(ErrorTemplate { args: &ARGS }.render().unwrap())
}

pub async fn not_found() -> Result<HttpResponse, Error> {
    Ok(not_found_page())
}
