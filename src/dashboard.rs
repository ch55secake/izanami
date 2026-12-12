use crate::Result;
use crate::backlog::{self, Backlog};
use serde::Deserialize;
use std::io::{Cursor, Write};
use std::net::Ipv4Addr;
use tiny_http::{Header, Method, Request, Response, Server};

type Reply = Response<Cursor<Vec<u8>>>;

pub fn serve(port: u16) -> Result<()> {
    let db = backlog::open()?;
    let server = Server::http((Ipv4Addr::LOCALHOST, port)).map_err(std::io::Error::other)?;
    let address = server.server_addr().to_ip().unwrap();
    let host = if address.port() == 80 {
        address.ip().to_string()
    } else {
        address.to_string()
    };
    println!("http://{host}");
    std::io::stdout().flush()?;
    for mut request in server.incoming_requests() {
        let response = route(&db, &mut request, &host).unwrap_or_else(|error| {
            eprintln!("Dashboard: {error}");
            error_reply(500, "Could not access the saved backlog.")
        });
        let _ = request.respond(response);
    }
    Ok(())
}

fn reply(status: u16, mime: &str, body: impl Into<Vec<u8>>) -> Reply {
    let mut response = Response::from_data(body).with_status_code(status);
    for (name, value) in [
        ("Content-Type", mime),
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
        ("Cross-Origin-Resource-Policy", "same-origin"),
        (
            "Content-Security-Policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        ),
    ] {
        response.add_header(Header::from_bytes(name, value).unwrap());
    }
    response
}

fn error_reply(status: u16, message: &str) -> Reply {
    reply(status, "text/plain; charset=utf-8", message)
}

fn header<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request
        .headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str())
}

fn route(db: &Backlog, request: &mut Request, host: &str) -> Result<Reply> {
    let origin = format!("http://{host}");
    if header(request, "Host") != Some(host)
        || header(request, "Origin").is_some_and(|value| value != origin)
    {
        return Ok(error_reply(403, "Use the local dashboard URL."));
    }
    if request.method() == &Method::Post && request.url() == "/api/review" {
        if header(request, "Origin") != Some(&origin)
            || header(request, "Content-Type") != Some("application/json")
        {
            return Ok(error_reply(
                403,
                "Use the local dashboard to review findings.",
            ));
        }
        return review(db, request);
    }
    if request.method() != &Method::Get {
        return Ok(error_reply(405, "Method not allowed."));
    }
    let response = match request.url() {
        "/mark.svg" => reply(200, "image/svg+xml", include_str!("dashboard/mark.svg")),
        "/" => reply(
            200,
            "text/html; charset=utf-8",
            include_str!("dashboard/index.html"),
        ),
        "/app.css" => reply(
            200,
            "text/css; charset=utf-8",
            include_str!("dashboard/app.css"),
        ),
        "/app.js" => reply(
            200,
            "text/javascript; charset=utf-8",
            include_str!("dashboard/app.js"),
        ),
        "/api/backlog" => reply(
            200,
            "application/json",
            serde_json::to_vec(&db.dashboard()?)?,
        ),
        path => {
            if let Some(id) = path
                .strip_prefix("/api/history/")
                .and_then(|s| s.parse().ok())
                && let Some(history) = db.dashboard_history(id)?
            {
                return Ok(reply(
                    200,
                    "application/json",
                    serde_json::to_vec(&history)?,
                ));
            }
            error_reply(404, "Not found. Refresh the backlog.")
        }
    };
    Ok(response)
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Decision {
    Dismiss {
        id: i64,
        snapshot: i64,
        reason: String,
    },
    Reopen {
        id: i64,
        snapshot: i64,
        previous: String,
    },
}

fn review(db: &Backlog, request: &mut Request) -> Result<Reply> {
    if !matches!(request.body_length(), Some(1..=16384)) {
        return Ok(error_reply(413, "Expected a review of at most 16 KiB."));
    }
    let changed = match serde_json::from_reader(request.as_reader()) {
        Ok(Decision::Dismiss {
            id,
            snapshot,
            reason,
        }) if !reason.trim().is_empty() => {
            db.set_dismissal(id, Some(reason.trim()), Some((snapshot, None)))?
        }
        Ok(Decision::Reopen {
            id,
            snapshot,
            previous,
        }) => db.set_dismissal(id, None, Some((snapshot, Some(&previous))))?,
        _ => {
            return Ok(error_reply(
                400,
                "Invalid review or missing dismissal reason.",
            ));
        }
    };
    if !changed {
        return Ok(error_reply(
            409,
            "The saved backlog changed. Refresh before reviewing this finding.",
        ));
    }
    Ok(reply(200, "application/json", "{}"))
}
