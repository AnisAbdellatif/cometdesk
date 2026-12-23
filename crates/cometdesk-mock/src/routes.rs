//! REST routes of the mock device. Entry point: `route`. Read this to add or change an endpoint.

use crate::Lock;
use std::sync::atomic::Ordering;

use crate::fixtures::result;
use crate::http::{Reply, Request};
use crate::stateful::streamer;
use crate::{Call, PASSWORD, State, TOTP, USER};

fn field(body: &str, k: &str) -> String {
    url::form_urlencoded::parse(body.as_bytes())
        .find(|(key, _)| key == k)
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

pub(crate) fn atx(state: &State) -> String {
    if state.config.atx {
        let on = state.dev.lk().atx_on;
        let power = if on { "on" } else { "off" };
        format!(
            r#"{{"enabled":true,"busy":false,"leds":{{"power":{on},"hdd":false}},"power":"{power}"}}"#
        )
    } else {
        result("atx")
    }
}

/// New power LED after an ATX action (`atx/power?action=` or `atx/click?button=`).
fn atx_after(on: bool, what: &str) -> bool {
    match what {
        "on" => true,
        "off" | "off_hard" | "power_long" => false,
        "power" => !on,
        _ => on, // reset_hard, reset
    }
}

/// Paths of every route, for answering a known path with the wrong method with 405.
const PATHS: &[&str] = &[
    "2fa/is_enabled",
    "auth/login",
    "auth/two_step_complete",
    "auth/logout",
    "info",
    "upgrade/version",
    "system/capability",
    "system/get_config",
    "system/set_config",
    "hid",
    "hid/keymaps",
    "hid/print",
    "msd",
    "msd/set_params",
    "msd/set_connected",
    "msd/remove",
    "msd/write",
    "wol/list",
    "wol/wake",
    "wol/add",
    "wol/remove",
    "atx",
    "atx/power",
    "atx/click",
    "streamer",
    "streamer/set_params",
    "streamer/snapshot",
    "upgrade/get_edid",
    "upgrade/edid_list",
    "upgrade/edid",
];

pub fn route(state: &State, req: &Request) -> Reply {
    if req.method == "BAD" {
        return Reply::error(400, "BadRequestError");
    }
    let (m, p) = (
        // HEAD is answered like GET (the writer drops the body).
        if req.method == "HEAD" {
            "GET"
        } else {
            req.method.as_str()
        },
        req.path.strip_prefix("/api/").unwrap_or(""),
    );
    match (m, p) {
        ("GET", "2fa/is_enabled") => {
            return Reply::ok(format!(r#"{{"enabled":{}}}"#, state.config.twofa));
        }
        ("POST", "auth/login") => return login(state, req),
        ("POST", "auth/two_step_complete") => return two_step(state, req),
        _ => {}
    }
    if !state.authed(req) {
        return Reply::error(401, "UnauthorizedError");
    }
    state.calls.lk().push(Call {
        method: req.method.clone(),
        path: req.path.clone(),
        query: req.query.clone(),
        body: req.body.clone(),
    });
    if req.path == crate::relay::STATUS_PATH
        && let Some(relay) = &state.relay
    {
        return Reply::bare(relay.status());
    }
    let atx_on = state.config.atx;
    match (m, p) {
        ("POST", "auth/logout") => {
            if let Some(t) = req.token() {
                state.tokens.lk().remove(t);
                let _ = state.push.send(crate::Push::CloseToken(t.into()));
            }
            Reply::ok("{}")
        }
        ("GET", "streamer") => Reply::ok(streamer(state)),
        ("GET", "atx") => Reply::ok(atx(state)),
        ("GET", "info") => Reply::ok(result("info")),
        ("GET", "upgrade/version") => Reply::ok(result("upgrade_version")),
        ("GET", "system/capability") => Reply::ok(result("system_capability")),
        ("GET", "hid") => Reply::ok(result("hid")),
        ("GET", "hid/keymaps") => Reply::ok(result("hid_keymaps")),
        ("POST", "atx/power" | "atx/click") if atx_on => {
            let what = url::form_urlencoded::parse(req.query.as_bytes())
                .find(|(k, _)| k == "action" || k == "button")
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default();
            {
                let mut dev = state.dev.lk();
                dev.atx_on = atx_after(dev.atx_on, &what);
            }
            state.push_json("atx", &atx(state));
            Reply::ok("{}")
        }
        ("POST", "atx/power" | "atx/click") => Reply::error(400, "AtxDisabledError"),
        ("POST", "hid/print" | "wol/wake") => Reply::ok("{}"),
        _ => crate::stateful::route(state, m, p, req).unwrap_or_else(|| {
            if PATHS.contains(&p) {
                Reply::error(405, "MethodNotAllowedError")
            } else {
                Reply::error(404, "NotFoundError")
            }
        }),
    }
}

fn login(state: &State, req: &Request) -> Reply {
    state.logins.fetch_add(1, Ordering::SeqCst);
    let want = if state.config.twofa {
        format!("{PASSWORD}{TOTP}")
    } else {
        PASSWORD.into()
    };
    if field(&req.body, "user") != USER
        || field(&req.body, "passwd") != want
        || state.password_changed.load(Ordering::SeqCst)
    {
        Reply::error(403, "ForbiddenError")
    } else if state.config.two_step {
        Reply::ok(r#"{"two_step_required":true,"two_step_token":"tst","expires_in":30}"#)
    } else {
        Reply::ok(format!(r#"{{"token":"{}"}}"#, state.issue_token()))
    }
}

fn two_step(state: &State, req: &Request) -> Reply {
    if field(&req.body, "two_step_token") != "tst" {
        Reply::error(403, "ForbiddenError")
    } else if state.polls.fetch_add(1, Ordering::SeqCst) < state.config.two_step_pending {
        Reply::ok(r#"{"status":"pending"}"#)
    } else {
        Reply::ok(format!(r#"{{"token":"{}"}}"#, state.issue_token()))
    }
}
