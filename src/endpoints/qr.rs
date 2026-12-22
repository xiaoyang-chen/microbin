use crate::args::{Args, ARGS};
use crate::endpoints::errors::not_found_page;
use crate::i18n::filters;
use crate::pasta::{parse_id, Pasta};
use crate::util::misc::{self, remove_expired};
use crate::AppState;
use actix_web::{get, web, HttpResponse};
use askama::Template;

#[derive(Template)]
#[template(path = "qr.html", escape = "none")]
struct QRTemplate<'a> {
    qr: &'a String,
    pasta: &'a Pasta,
    args: &'a Args,
}

#[get("/qr/{id}")]
pub async fn getqr(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    let Some(u64_id) = parse_id(id.as_str()) else {
        return not_found_page();
    };

    let mut pastas = data.pastas.lock().unwrap();
    remove_expired(&mut pastas);

    let Some(index) = pastas.iter().position(|pasta| pasta.id == u64_id) else {
        return not_found_page();
    };

    let svg = misc::string_to_qr_svg(&match pastas[index].pasta_type.as_str() {
        "url" => match ARGS.short_path.as_ref() {
            Some(short) => format!("{short}/u/{id}"),
            _ => format!("{}/url/{}", &ARGS.public_path_as_str(), &id),
        },
        _ => match ARGS.short_path.as_ref() {
            Some(short) => format!("{short}/p/{id}"),
            _ => format!("{}/uploaded/{}", &ARGS.public_path_as_str(), &id),
        },
    });

    HttpResponse::Ok().content_type("text/html; charset=utf-8").body(
        QRTemplate {
            qr: &svg,
            pasta: &pastas[index],
            args: &ARGS,
        }
        .render()
        .unwrap(),
    )
}
