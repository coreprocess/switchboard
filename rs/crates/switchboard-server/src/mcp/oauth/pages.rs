//! The two pages a person may see on the way through a sign-in.

use axum::{
    http::{StatusCode, header},
    response::{Html, IntoResponse, Response},
};

/// No `form-action`: browsers apply it to every address a form leads to, and Entra may pass people on to the sign-in
/// of their own organisation. Nothing on these pages could add a form.
const CONTENT_POLICY: &str =
    "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'";

const STYLE: &str = "body{font-family:system-ui,sans-serif;max-width:34rem;margin:4rem auto;padding:0 1rem;\
line-height:1.5;color-scheme:light dark}button{font:inherit;padding:.6rem 1.2rem}";

/// Names the program that asks and lets the person go on. What the program is called is its own claim; where the
/// answer goes is checked.
pub fn consent(action: &str, name: Option<&str>, host: &str, attempt: &str) -> Response {
    let name = escape(name.unwrap_or("A program"));
    let host = escape(host);
    let body = format!(
        "<p><strong>{name}</strong> on this computer (<code>{host}</code>) wants to work with Switchboard's agents in \
         your name. It can start agents, and read, message and stop those you can. It cannot approve what an agent \
         wants to do.</p>\
         <p>Go on only if you started this sign-in yourself.</p>\
         <form method=\"post\" action=\"{action}\">\
         <input type=\"hidden\" name=\"attempt\" value=\"{attempt}\">\
         <button type=\"submit\">Sign in with Microsoft</button></form>"
    );
    page(StatusCode::OK, "Sign in to Switchboard", &body)
}

pub fn refusal(reason: &str) -> Response {
    let body = format!("<p>{}</p>", escape(reason));
    page(StatusCode::BAD_REQUEST, "The sign-in did not work", &body)
}

fn page(status: StatusCode, title: &str, body: &str) -> Response {
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{title}</title>\
         <style>{STYLE}</style></head><body><h1>{title}</h1>{body}</body></html>"
    );
    let headers = [
        (header::CONTENT_SECURITY_POLICY, CONTENT_POLICY),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
    ];
    (status, headers, Html(html)).into_response()
}

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_text_and_nothing_else() {
        assert_eq!(
            escape(r#"<b onload="x('&')">"#),
            "&lt;b onload=&quot;x(&#39;&amp;&#39;)&quot;&gt;"
        );
    }
}
