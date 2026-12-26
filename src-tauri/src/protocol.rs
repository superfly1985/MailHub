//! `http://mailhub.localhost/cid/<邮件 id>/<token>`：邮件里的内嵌图片。
//! 正文经清洗后放在沙箱 iframe 里，内嵌图片走这个地址取，不用连发件人的服务器。

use std::borrow::Cow;

use tauri::http::{Request, Response, header};
use tauri::{Manager, Runtime, UriSchemeContext};

use crate::state::AppState;

pub const SCHEME: &str = "mailhub";

pub fn handle<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    req: Request<Vec<u8>>,
) -> Response<Cow<'static, [u8]>> {
    let not_found = || {
        Response::builder()
            .status(404)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Cow::Borrowed(&b"not found"[..]))
            .expect("static response")
    };
    let Some((id, token)) = parse(req.uri().path()) else {
        return not_found();
    };
    let state = ctx.app_handle().state::<AppState>();
    match state.service.cid_image(id, &token) {
        Ok((data, content_type)) => Response::builder()
            .status(200)
            .header(header::CONTENT_TYPE, content_type)
            // 邮件 id + token 已经唯一确定这张图，放心长缓存
            .header(header::CACHE_CONTROL, "private, max-age=31536000, immutable")
            .body(Cow::Owned(data))
            .expect("static response"),
        Err(_) => not_found(),
    }
}

/// `/cid/12/ABC.123%40x` → `(12, "ABC.123@x")`
fn parse(path: &str) -> Option<(i64, String)> {
    let mut parts = path.trim_start_matches('/').split('/');
    match (parts.next()?, parts.next()?, parts.next()?, parts.next()) {
        ("cid", id, token, None) => Some((id.parse().ok()?, mailhub_core::http::url_decode(token))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn parses_cid_paths() {
        assert_eq!(parse("/cid/12/ABC.123%40x"), Some((12, "ABC.123@x".into())));
        assert_eq!(parse("/cid/3/a.png"), Some((3, "a.png".into())));
        assert_eq!(parse("/cid/3"), None);
        assert_eq!(parse("/cid/x/a"), None);
        assert_eq!(parse("/view/3"), None);
    }
}
