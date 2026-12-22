use actix_multipart::Multipart;
use actix_web::{get, post, web, Error, HttpResponse};

use crate::args::ARGS;
use crate::endpoints::errors::not_found_page;
use crate::pasta::{parse_id, remove_attachment_dirs};
use crate::util::auth;
use crate::util::db::delete;
use crate::util::misc::remove_expired;
use crate::AppState;

fn redirect_to(location: String) -> HttpResponse {
    HttpResponse::Found()
        .append_header(("Location", location))
        .finish()
}

#[get("/remove/{id}")]
pub async fn remove(data: web::Data<AppState>, id: web::Path<String>) -> HttpResponse {
    let Some(id) = parse_id(id.as_str()) else {
        return not_found_page();
    };

    let mut pastas = data.pastas.lock().unwrap();
    remove_expired(&mut pastas);

    let Some(pasta) = pastas.iter().find(|pasta| pasta.id == id) else {
        return not_found_page();
    };

    if !pasta.editable || pasta.write_requires_password() || pasta.write_refused() {
        return redirect_to(format!(
            "{}/auth_remove_private/{}",
            ARGS.public_path_as_str(),
            pasta.id_as_animals()
        ));
    }

    HttpResponse::MethodNotAllowed()
        .content_type("text/plain; charset=utf-8")
        .body(crate::i18n::tr("Use POST to remove this upload."))
}

#[post("/remove/{id}")]
pub async fn post_remove(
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

    let needs_password = !pastas[index].editable
        || pastas[index].write_requires_password()
        || pastas[index].write_refused();
    if needs_password {
        if password.is_empty() {
            return Ok(redirect_to(format!(
                "{}/auth_remove_private/{}",
                ARGS.public_path_as_str(),
                pastas[index].id_as_animals()
            )));
        }

        let mut password_correct = password == *ARGS.auth_admin_password;
        if !password_correct {
            password_correct = auth::verify_write_password(&pastas[index], &password);
        }
        if !password_correct {
            return Ok(redirect_to(format!(
                "{}/auth_remove_private/{}/incorrect",
                ARGS.public_path_as_str(),
                pastas[index].id_as_animals()
            )));
        }
    }

    remove_attachment_dirs(id);
    pastas.remove(index);
    delete(Some(&pastas), Some(id));

    Ok(redirect_to(format!("{}/list", ARGS.public_path_as_str())))
}
