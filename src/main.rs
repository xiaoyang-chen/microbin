extern crate core;

use crate::args::ARGS;
use crate::endpoints::{
    admin, archive, auth_admin, auth_upload, create, edit, errors, file, guide, lang, list,
    pasta as pasta_endpoint, qr, remove, static_resources,
};
use crate::pasta::Pasta;
use crate::util::db::read_all;
use crate::util::telemetry::start_telemetry_thread;
use actix_web::middleware::Condition;
use actix_web::{middleware, web, App, HttpServer};
use actix_web_httpauth::middleware::HttpAuthentication;
use chrono::Local;
use env_logger::Builder;
use log::LevelFilter;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::sync::Mutex;

pub mod args;
pub mod i18n;
pub mod pasta;

pub mod util {
    pub mod animalnumbers;
    pub mod auth;
    pub mod db;
    pub mod db_json;
    #[cfg(feature = "default")]
    pub mod db_sqlite;
    pub mod hashids;
    pub mod misc;
    pub mod syntaxhighlighter;
    pub mod telemetry;
    #[cfg(feature = "__default-tls")]
    pub mod tls;
    pub mod version;
    pub mod http_client;
}

pub mod endpoints {
    pub mod admin;
    pub mod archive;
    pub mod auth_admin;
    pub mod auth_upload;
    pub mod create;
    pub mod edit;
    pub mod errors;
    pub mod file;
    pub mod guide;
    pub mod lang;
    pub mod list;
    pub mod pasta;
    pub mod qr;
    pub mod remove;
    pub mod static_resources;
}

#[derive(Clone, Copy)]
pub struct OwnerToken {
    pub id: u64,
    pub expiry: i64,
}

pub struct AppState {
    pub pastas: Mutex<Vec<Pasta>>,
    pub reserved_ids: Mutex<HashSet<u64>>,
    pub owner_tokens: Mutex<HashMap<String, OwnerToken>>,
}

/// 为每个请求协商界面语言，并建立 task-local 作用域。
///
/// 必须是 task-local 而不是 thread-local：actix 每个 worker 线程跑一个
/// `LocalSet`，同一线程上会交错轮询多个请求的 future，thread-local 会被覆盖。
async fn lang_middleware(
    req: actix_web::dev::ServiceRequest,
    next: actix_web::middleware::Next<impl actix_web::body::MessageBody>,
) -> Result<
    actix_web::dev::ServiceResponse<impl actix_web::body::MessageBody>,
    actix_web::Error,
> {
    let lang = i18n::negotiate(req.request());
    i18n::with_lang(lang, next.call(req)).await
}

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    Builder::new()
        .format(|buf, record| {
            writeln!(
                buf,
                "{} [{}] - {}",
                Local::now().format("%Y-%m-%dT%H:%M:%S"),
                record.level(),
                record.args()
            )
        })
        .filter(None, LevelFilter::Info)
        .init();

    let scheme = if ARGS.https_enabled() { "https" } else { "http" };
    log::info!(
        "MicroBin starting on {}://{}:{}",
        scheme,
        ARGS.bind.to_string(),
        ARGS.port.to_string()
    );

    #[cfg(not(feature = "__default-tls"))]
    {
        if ARGS.https_enabled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                "HTTPS support is unavailable in this build; use the default features (OpenSSL) to enable it",
            ));
        }
    }

    for warning in ARGS.config_warnings() {
        log::warn!("Config check: {}", warning);
    }

    match fs::create_dir_all(format!("{}/public", ARGS.data_dir)) {
        Ok(dir) => dir,
        Err(error) => {
            log::error!(
                "Couldn't create data directory {}/attachments/: {:?}",
                ARGS.data_dir,
                error
            );
            panic!(
                "Couldn't create data directory {}/attachments/: {:?}",
                ARGS.data_dir, error
            );
        }
    };

    let data = web::Data::new(AppState {
        pastas: Mutex::new(read_all()),
        reserved_ids: Mutex::new(HashSet::new()),
        owner_tokens: Mutex::new(HashMap::new()),
    });

    if !ARGS.disable_telemetry {
        start_telemetry_thread();
    }

    let server = HttpServer::new(move || {
        App::new()
            .app_data(data.clone())
            // 语言中间件放在最外层：它要为**整个请求**建立 task-local 作用域，
            // 这样 handler 里的 tr() 与模板渲染都能看到同一个语言。
            .wrap(middleware::from_fn(lang_middleware))
            .wrap(middleware::NormalizePath::trim())
            .wrap(
                middleware::Logger::new(r#"%{r}a "%r" %s %b "%{Referer}i" "%{User-Agent}i" %T"#)
            // `%{r}a` is actix's built‑in "real ip" token, which uses
            // ConnectionInfo::realip_remote_addr(). it picks up headers like
            // X-Real-IP / X-Forwarded-For when the framework is behind a proxy.
            )
            // Conditional / Public Services
            .service(lang::set_lang)
            .service(pasta_endpoint::getpasta)
            .service(pasta_endpoint::postpasta)
            .service(pasta_endpoint::getshortpasta)
            .service(pasta_endpoint::postshortpasta)
            .service(pasta_endpoint::getrawpasta)
            .service(pasta_endpoint::postrawpasta)
            .service(pasta_endpoint::redirecturl)
            .service(pasta_endpoint::postredirecturl)
            .service(pasta_endpoint::shortredirecturl)
            .service(qr::getqr)
            .service(file::get_file)
            .service(archive::get_archive)
            .service(archive::post_archive)
            .service(file::post_secure_file)
            .service(static_resources::static_resources)
            .service(guide::guide)
            .service(auth_upload::auth_file_with_status)
            .service(auth_upload::auth_upload_with_status)
            .service(auth_upload::auth_raw_pasta_with_status)
            .service(auth_upload::auth_url_with_status)
            .service(auth_upload::auth_edit_private_with_status)
            .service(auth_upload::auth_remove_private_with_status)
            .service(auth_upload::auth_file)
            .service(auth_upload::auth_upload)
            .service(auth_upload::auth_raw_pasta)
            .service(auth_upload::auth_url)
            .service(auth_upload::auth_edit_private)
            .service(auth_upload::auth_remove_private)
            // Protected Services (Require Login)
            .service(
                web::scope("")
                    .wrap(Condition::new(
                        ARGS.auth_basic_username
                            .as_ref()
                            .map_or(false, |value| !value.trim().is_empty())
                            && ARGS
                                .auth_basic_password
                                .as_ref()
                                .map_or(false, |value| !value.trim().is_empty()),
                        HttpAuthentication::basic(util::auth::auth_validator),
                    ))
                    .service(create::index)
                    .service(auth_admin::auth_admin)
                    .service(auth_admin::auth_admin_with_status)
                    .service(edit::get_edit)
                    .service(edit::get_edit_with_status)
                    .service(edit::post_edit)
                    .service(edit::post_edit_private)
                    .service(edit::post_submit_edit_private)
                    .service(admin::get_admin)
                    .service(admin::post_admin)
                    .service(remove::remove)
                    .service(remove::post_remove)
                    .service(list::list)
                    .service(web::resource("/uploaded").route(web::post().to(create::create)))
                    .service(create::index_with_status)
            )
            .default_service(web::route().to(errors::not_found))
    })
    .workers(ARGS.threads as usize);

    #[cfg(feature = "__default-tls")]
    let server = if ARGS.https_enabled() {
        server.bind_openssl((ARGS.bind, ARGS.port), util::tls::acceptor_builder()?)?
    } else {
        server.bind((ARGS.bind, ARGS.port))?
    };

    #[cfg(not(feature = "__default-tls"))]
    let server = server.bind((ARGS.bind, ARGS.port))?;

    server.run().await
}
