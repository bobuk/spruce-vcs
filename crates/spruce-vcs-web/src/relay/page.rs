//! The local page «Доступ с телефона» (`/relay`), for who sits at this computer, and the pages of the phone that belong to
//! no repository.

use super::store::{Allow, State, Store, Viewer};
use crate::auth::{Access, REPOSITORIES, Via};
use crate::html::{ago, bare_page, esc, page, pill, qparam};
use crate::review::{self, hidden_token};
use crate::{HTML, Resp, TEXT};
use spruce_vcs_core::error::{Error, Result, USAGE};
use spruce_vcs_core::repo::Repo;
use std::collections::HashMap;
use std::path::Path;

/// Where the local page is.
pub const AT: &str = "/relay";

// ---------- on the phone ----------

/// The repositories, for a paired device.
pub fn chooser(state: &State, viewers: &[Viewer]) -> String {
    let rows: String = state
        .repositories
        .iter()
        .map(|r| {
            let name = format!(
                "<div class=\"title\">{}</div><div class=\"sub\"><code>{}</code></div>",
                esc(&r.name()),
                esc(&r.root.display().to_string())
            );
            match viewers.iter().find(|v| v.root == r.root) {
                Some(v) => format!(
                    "<a class=\"row\" href=\"{REPOSITORIES}{}/\">{name}<div class=\"side\">{}</div></a>",
                    esc(&r.id),
                    if v.read_only { pill("plain", "read only") } else { String::new() }
                ),
                None => format!(
                    "<div class=\"row\">{name}<div class=\"side\">{}</div></div>",
                    pill("closed", "viewer not running")
                ),
            }
        })
        .collect();
    let rows = match rows.is_empty() {
        true => "<div class=\"empty\">No repository is selected on the computer.</div>".to_string(),
        false => rows,
    };
    bare_page(
        "Repositories",
        &format!("<section class=\"card\" id=\"repositories\"><div class=\"rows\">{rows}</div></section>"),
    )
}

/// In the place of what a device may not have. It names nothing.
pub fn refusal(why: &str) -> String {
    let body = format!(
        "<section class=\"card\"><div class=\"note\">{}</div><div class=\"body\"><a class=\"button\" href=\"/\">\
         Repositories</a></div></section>",
        esc(why)
    );
    bare_page("Not possible", &body)
}

// ---------- at the computer ----------

/// Everything at [`AT`]. Only a local visitor gets here: not one of the proxy, logged in or not, and not a phone, whose
/// requests never pass through here.
pub fn local(root: &Path, access: Access, method: &str, path: &str, query: &str, body: &[u8]) -> Resp {
    if access.via != Via::Local {
        return Resp::new(403, TEXT, "forbidden: access from a phone is managed at the computer itself");
    }
    let store = match Store::personal() {
        Ok(s) => s,
        Err(e) => return Resp::new(500, HTML, crate::error_page("Phone access", &e.message)),
    };
    let repo = match crate::open(root) {
        Ok(r) => r,
        Err(e) => return Resp::new(500, HTML, crate::error_page("Phone access", &e.message)),
    };
    let what = path.strip_prefix(AT).unwrap_or("").trim_start_matches('/');
    if method != "POST" {
        return match what {
            "" => Resp::new(200, HTML, manage(&store, &repo, access, query, "")),
            _ => Resp::new(404, HTML, crate::error_page("Not found", "Nothing lives at this address.")),
        };
    }
    if !access.act {
        return Resp::new(403, TEXT, "forbidden: this server is read-only");
    }
    let form = review::form(body);
    if !review::good_token(&form) {
        return Resp::new(403, TEXT, "forbidden: missing or stale form token; reload the page");
    }
    if what == "pair" {
        // the code is in this answer alone: a page to go to would need it, or a name for it, in an address
        let allow = form.get("allow").and_then(|a| Allow::parse(a));
        let made = allow
            .ok_or_else(|| Error::new(USAGE, "bad_permission", "choose what the device may do"))
            .and_then(|a| super::offer(&store, a))
            .and_then(|p| code_card(&store, &p));
        return match made {
            Ok(card) => Resp::new(200, HTML, manage(&store, &repo, access, "", &card)),
            Err(e) => Resp::see_other(review::flash_at(Err(e), AT)),
        };
    }
    match change(&store, &repo, what, &form) {
        Some(done) => Resp::see_other(review::flash_at(done, AT)),
        None => Resp::new(404, TEXT, "not found"),
    }
}

fn change(store: &Store, repo: &Repo, what: &str, form: &HashMap<String, String>) -> Option<Result<String>> {
    let field = |k: &str| form.get(k).map(|v| v.trim()).unwrap_or_default();
    Some(match what {
        "enable" => super::turn_on(store).map(|()| "Access from a phone is on.".to_string()),
        "disable" => super::turn_off(store).map(|()| "Access from a phone is off.".to_string()),
        "add" => add(store, repo, field("path")),
        "remove" => super::deselect(store, field("id")).map(|e| format!("{} is no longer open to devices.", e.name())),
        "revoke" => super::take_away(store, field("id")).map(|d| format!("{} has no access any more.", d.name)),
        _ => return None,
    })
}

fn add(store: &Store, repo: &Repo, path: &str) -> Result<String> {
    let other;
    let repo = match path {
        "" => repo,
        p if Path::new(p).is_absolute() => {
            other = crate::open(Path::new(p))?;
            &other
        }
        _ => return Err(Error::new(USAGE, "bad_path", "write the whole path of the repository, from /")),
    };
    super::select(store, repo).map(|e| format!("{} is open to paired devices.", e.name()))
}

fn code_card(store: &Store, p: &super::Pairing) -> Result<String> {
    Ok(format!(
        "<section class=\"card go\" id=\"code\"><h2>Code for one device · {}</h2><div class=\"body pairing\">{}\
         <div><p>Open <code>{}</code> on the phone and give it this code. It works once and for {} minutes.</p><textarea readonly rows=\"5\" aria-label=\"Pairing code\">{}</textarea></div></div></section>",
        p.allow.words(),
        super::svg_qr(&p.code)?,
        esc(&super::page_of_service(store)?),
        blindrelay::pairing::OFFER_TTL / 60,
        esc(&p.code)
    ))
}

fn button(what: &str, id: &str, cls: &str, label: &str) -> String {
    let id = if id.is_empty() {
        String::new()
    } else {
        format!("<input type=\"hidden\" name=\"id\" value=\"{}\">", esc(id))
    };
    format!(
        "<form method=\"post\" action=\"{AT}/{what}\">{}{id}<button class=\"{cls}\">{label}</button></form>",
        hidden_token()
    )
}

fn manage(store: &Store, repo: &Repo, access: Access, query: &str, code: &str) -> String {
    let name = crate::pages::repo_name(&repo.root);
    let mut body = "<div class=\"head\"><h1>Phone access <span class=\"muted\" lang=\"ru\">Доступ с телефона</span></h1>\
                    <div class=\"line\">the pages of the selected repositories on a paired phone or browser, through a relay \
                    that cannot read them</div></div>"
        .to_string();
    if qparam(query, "flash").is_some() {
        body.push_str(&review::flash(query));
    }
    let state = match store.load() {
        Ok(s) => s,
        Err(e) => {
            body.push_str(&format!("<div class=\"hint warn\"><span>{}</span></div>", esc(&e.message)));
            return page(&name, "Phone", "Phone access", &body);
        }
    };
    let act = access.act;
    let shown = |html: String| if act { html } else { String::new() };
    if !act {
        body.push_str(
            "<div class=\"hint\"><span>This viewer is read-only: change it on the command line</span>\
             <code>spruce serve relay --help</code></div>",
        );
    }
    body.push_str(code);
    body.push_str(&connection_card(store, &state, act));
    body.push_str(&repositories_card(store, &state, repo, act));
    if state.enabled {
        body.push_str(&shown(pair_card()));
    }
    body.push_str(&devices_card(&state, act));
    page(&name, "Phone", "Phone access", &body)
}

fn connection_card(store: &Store, state: &State, act: bool) -> String {
    let (word, why) = super::connection(store, state);
    let kind = match word {
        "connected" => "ready",
        "failed" => "warn",
        _ => "plain",
    };
    let service = match super::service(store) {
        Ok(s) => format!("<span>service <code>{}</code></span>", esc(&s)),
        Err(e) => format!("<span class=\"text\">{}</span>", esc(&e.message)),
    };
    let why = why.map(|w| format!("<span id=\"problem\">{}</span>", esc(&w))).unwrap_or_default();
    let switch = match (act, state.enabled) {
        (false, _) => String::new(),
        (_, true) => button("disable", "", "warn", "Turn off"),
        (_, false) => button("enable", "", "primary", "Turn on"),
    };
    format!(
        "<section class=\"card\" id=\"connection\" data-state=\"{word}\"><h2>Connection</h2><div class=\"row\">\
         <div class=\"title\">{}</div><div class=\"sub\">{why}{service}</div><div class=\"side\">{switch}</div></div></section>",
        pill(kind, &word.replace('_', " ")),
    )
}

fn repositories_card(store: &Store, state: &State, repo: &Repo, act: bool) -> String {
    let viewers = store.viewers();
    let mut rows = String::new();
    for r in &state.repositories {
        let runs = match viewers.iter().find(|v| v.root == r.root) {
            Some(v) if v.read_only => pill("plain", "read only"),
            Some(_) => pill("ready", "running"),
            None => pill("closed", "viewer not running"),
        };
        rows.push_str(&format!(
            "<div class=\"row\"><div class=\"title\">{}</div><div class=\"sub\"><code>{}</code></div>\
             <div class=\"side\">{runs}{}</div></div>",
            esc(&r.name()),
            esc(&r.root.display().to_string()),
            if act { button("remove", &r.id, "", "Remove") } else { String::new() }
        ));
    }
    if rows.is_empty() {
        rows.push_str("<div class=\"empty\">None is selected: a paired device sees nothing.</div>");
    }
    if act {
        let here = super::place(repo);
        if !state.repositories.iter().any(|r| r.root == here) {
            rows.push_str(&format!(
                "<div class=\"body\">{}</div>",
                button("add", "", "primary", "Add this repository")
            ));
        }
        rows.push_str(&format!(
            "<form class=\"act\" method=\"post\" action=\"{AT}/add\">{}<input name=\"path\" required \
             aria-label=\"Path of another repository\" placeholder=\"/path/of/another/repository\">\
             <button>Add</button></form>",
            hidden_token()
        ));
    }
    format!("<section class=\"card\" id=\"repositories\"><h2>Repositories on the phone</h2>{rows}</section>")
}

fn pair_card() -> String {
    format!(
        "<section class=\"card\" id=\"pair\"><h2>Pair a device</h2><form class=\"act choose\" method=\"post\" \
         action=\"{AT}/pair\">{}<label><input type=\"radio\" name=\"allow\" value=\"read\" checked> Read only</label>\
         <label><input type=\"radio\" name=\"allow\" value=\"act\"> Read and act: comment, approve, merge, close</label>\
         <button class=\"primary\">Make a code</button></form></section>",
        hidden_token()
    )
}

fn devices_card(state: &State, act: bool) -> String {
    let mut rows = String::new();
    // the last one paired first
    for d in state.devices.iter().rev() {
        let (what, end) = match d.revoked {
            true => (pill("closed", "revoked"), String::new()),
            false => (pill("plain", d.allow.words()), button("revoke", &d.id, "warn", "Revoke")),
        };
        rows.push_str(&format!(
            "<div class=\"row\" data-device=\"{0}\"><div class=\"title\">{1}</div><div class=\"sub\"><code>{0}</code>\
             <span>{2}</span><span>paired {3}</span></div><div class=\"side\">{what}{4}</div></div>",
            esc(&d.id),
            esc(&d.name),
            esc(&d.kind),
            ago(&d.paired),
            if act { end } else { String::new() }
        ));
    }
    if rows.is_empty() {
        rows.push_str("<div class=\"empty\">No device is paired.</div>");
    }
    format!("<section class=\"card\" id=\"devices\"><h2>Devices</h2>{rows}</section>")
}
