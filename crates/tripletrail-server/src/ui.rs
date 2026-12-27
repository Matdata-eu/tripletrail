//! The web UI, served at `/$/ui/`: a small page in the MatGUI style to manage datasets
//! (create, attach, detach, swap aliases, upload, back up) and to query them with MatGUI.
//!
//! MatGUI is embedded (gzipped) so the UI works without network access; `--matgui-url`
//! loads it from a CDN instead and leaves the embedded copy unused.

use crate::branding::{Branding, Image};
use crate::{HttpError, Reply, State, request_header};
use std::io::Read;
use tiny_http::Request;
use tripletrail::geo::sync::RwLockUnpoisoned;

const INDEX: &str = include_str!("../ui/admin/index.html");
const APP_JS: &str = include_str!("../ui/admin/app.js");
const GRAPHQL_JS: &str = include_str!("../ui/tools/graphql.js");
const APP_CSS: &str = include_str!("../ui/core/app.css");
const GUIDE_JS: &str = include_str!("../ui/admin/guide.js");
const WORKBENCH_JS: &str = include_str!("../ui/admin/workbench.js");
const ACCESS_JS: &str = include_str!("../ui/admin/access.js");
const DESCRIBE_MAP_JS: &str = include_str!("../ui/tools/describe-map.js");
const DESCRIBE_JS: &str = include_str!("../ui/tools/describe.js");
const MAP_JS: &str = include_str!("../ui/tools/map.js");
const MAP_TOOLS_JS: &str = include_str!("../ui/tools/map-tools.js");
const MAP_OGC_JS: &str = include_str!("../ui/tools/map-ogc.js");
const MAP_CONTEXT_JS: &str = include_str!("../ui/tools/map-context.js");
const MAP_REFRESH_JS: &str = include_str!("../ui/tools/map-refresh.js");
const MAP_SHARE_JS: &str = include_str!("../ui/core/map-share.js");
const MAP_OVERVIEW_JS: &str = include_str!("../ui/tools/map-overview.js");
const SEARCH_JS: &str = include_str!("../ui/admin/search.js");
const SHAPES_JS: &str = include_str!("../ui/admin/shapes.js");
const DATASETS_TABLE_JS: &str = include_str!("../ui/admin/datasets-table.js");
const SHAPES_DRAFT_JS: &str = include_str!("../ui/admin/shapes-draft.js");
const SHAPES_LENS_JS: &str = include_str!("../ui/admin/shapes-lens.js");
const SHAPES_CHANGES_JS: &str = include_str!("../ui/admin/shapes-changes.js");
const SHAPES_DIAGRAM_JS: &str = include_str!("../ui/admin/shapes-diagram.js");
const SHAPES_TABLE_JS: &str = include_str!("../ui/admin/shapes-table.js");
const EXPLORE_JS: &str = include_str!("../ui/tools/explore.js");
const API_JS: &str = include_str!("../ui/tools/api.js");
const AI_JS: &str = include_str!("../ui/tools/ai.js");
const BUILDER_JS: &str = include_str!("../ui/tools/builder.js");
const SEARCH_FACETS_JS: &str = include_str!("../ui/tools/search-facets.js");
const SEARCH_MAP_JS: &str = include_str!("../ui/tools/search-map.js");
const SEARCH_NEAR_JS: &str = include_str!("../ui/tools/search-near.js");
const SEARCH_WHERE_JS: &str = include_str!("../ui/tools/search-where.js");
const SEARCH_SORT_JS: &str = include_str!("../ui/tools/search-sort.js");
const IMPORT_JS: &str = include_str!("../ui/admin/import.js");
const RECORDS_JS: &str = include_str!("../ui/admin/records.js");
const RECORDS_EDIT_JS: &str = include_str!("../ui/admin/records-edit.js");
const RECORDS_GRID_JS: &str = include_str!("../ui/admin/records-grid.js");
const RECORDS_BULK_JS: &str = include_str!("../ui/admin/records-bulk.js");
const RECORDS_GEOMETRY_JS: &str = include_str!("../ui/admin/records-geometry.js");
const RECORDS_IMPORT_JS: &str = include_str!("../ui/admin/records-import.js");
const RECORDS_COLUMN_JS: &str = include_str!("../ui/admin/records-column.js");
const FORMS_JS: &str = include_str!("../ui/core/forms.js");
const ROW_RULES_JS: &str = include_str!("../ui/admin/row-rules.js");
const BASE_JS: &str = include_str!("../ui/core/base.js");
const CONTEXT_JS: &str = include_str!("../ui/core/context.js");
const KIT_JS: &str = include_str!("../ui/core/kit.js");
const QUERY_JS: &str = include_str!("../ui/tools/query.js");
const MODULES_JS: &str = include_str!("../ui/admin/modules.js");
const TEXT_JS: &str = include_str!("../ui/core/text.js");
const WKT_JS: &str = include_str!("../ui/core/wkt.js");
const TOOLS_HTML: &str = include_str!("../ui/tools/index.html");
const SHELL_JS: &str = include_str!("../ui/tools/shell.js");
const SIGN_IN_JS: &str = include_str!("../ui/tools/sign-in.js");
const THEME_JS: &str = include_str!("../ui/tools/theme.js");
const BOOT_JS: &str = include_str!("../ui/tools/boot.js");

/// The ES modules of the web UI (#41), served under their folders (`/$/ui/tools/map.js`) so
/// that their imports (`../core/map-share.js`) resolve as the files lie.
const MODULES: &[(&str, &str, &str)] = &[
    ("core", "context.js", CONTEXT_JS),
    ("core", "kit.js", KIT_JS),
    ("core", "text.js", TEXT_JS),
    ("core", "forms.js", FORMS_JS),
    ("core", "wkt.js", WKT_JS),
    ("core", "map-share.js", MAP_SHARE_JS),
    ("tools", "ai.js", AI_JS),
    ("tools", "query.js", QUERY_JS),
    ("tools", "map.js", MAP_JS),
    ("tools", "map-tools.js", MAP_TOOLS_JS),
    ("tools", "map-ogc.js", MAP_OGC_JS),
    ("tools", "map-context.js", MAP_CONTEXT_JS),
    ("tools", "map-refresh.js", MAP_REFRESH_JS),
    ("tools", "map-overview.js", MAP_OVERVIEW_JS),
    ("tools", "builder.js", BUILDER_JS),
    ("tools", "search-facets.js", SEARCH_FACETS_JS),
    ("tools", "search-map.js", SEARCH_MAP_JS),
    ("tools", "search-near.js", SEARCH_NEAR_JS),
    ("tools", "search-sort.js", SEARCH_SORT_JS),
    ("tools", "search-where.js", SEARCH_WHERE_JS),
    ("tools", "explore.js", EXPLORE_JS),
    ("tools", "api.js", API_JS),
    ("tools", "graphql.js", GRAPHQL_JS),
    ("tools", "shell.js", SHELL_JS),
    ("tools", "sign-in.js", SIGN_IN_JS),
    ("admin", "modules.js", MODULES_JS),
];

/// Release notes for the What's new dialog, newest first.
pub(crate) const WHATS_NEW: &str = include_str!("../ui/whats-new.json");
const ICON: &str = include_str!("../ui/icon.svg");

/// MatGUI 6.19.0's build files: (name, media type, bytes, gzipped).
const MATGUI: &[(&str, &str, &[u8], bool)] = &[
    (
        "yasgui.min.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../ui/vendor/matgui/yasgui.min.js.gz"),
        true,
    ),
    (
        "yasgui.min.css",
        "text/css; charset=utf-8",
        include_bytes!("../ui/vendor/matgui/yasgui.min.css.gz"),
        true,
    ),
    (
        "yasgui-fa-solid-900-XY6737PV.woff2",
        "font/woff2",
        include_bytes!("../ui/vendor/matgui/yasgui-fa-solid-900-XY6737PV.woff2"),
        false,
    ),
    (
        "yasgui-layers-2x-TBM42ERR.png",
        "image/png",
        include_bytes!("../ui/vendor/matgui/yasgui-layers-2x-TBM42ERR.png"),
        false,
    ),
    (
        "yasgui-layers-55W3Q4RM.png",
        "image/png",
        include_bytes!("../ui/vendor/matgui/yasgui-layers-55W3Q4RM.png"),
        false,
    ),
    (
        "yasgui-marker-icon-2V3QKKVC.png",
        "image/png",
        include_bytes!("../ui/vendor/matgui/yasgui-marker-icon-2V3QKKVC.png"),
        false,
    ),
    (
        "yasgui-spritesheet-2x-KORMVNAU.png",
        "image/png",
        include_bytes!("../ui/vendor/matgui/yasgui-spritesheet-2x-KORMVNAU.png"),
        false,
    ),
    (
        "yasgui-spritesheet-YHL5CRRG.png",
        "image/png",
        include_bytes!("../ui/vendor/matgui/yasgui-spritesheet-YHL5CRRG.png"),
        false,
    ),
    (
        "LICENSE",
        "text/plain; charset=utf-8",
        include_bytes!("../ui/vendor/matgui/LICENSE"),
        false,
    ),
];

/// The Workbench's editor and tables (#402), both MIT: CodeMirror 6 bundled by
/// `ui/vendor/codemirror/src/build.sh` (with cm6-graphql and graphql-js for the GraphQL page,
/// #1493), and Tabulator 6.3.1's build. Always embedded.
const WORKBENCH_VENDOR: &[(&str, &str, &[u8], bool)] = &[
    // MapLibre GL JS 6.16.0 (BSD-3-Clause), for the describe pages' map; its module loads
    // its worker from beside it.
    (
        "maplibre/maplibre-gl.mjs",
        "text/javascript; charset=utf-8",
        include_bytes!("../ui/vendor/maplibre/maplibre-gl.mjs.gz"),
        true,
    ),
    (
        "maplibre/maplibre-gl-worker.mjs",
        "text/javascript; charset=utf-8",
        include_bytes!("../ui/vendor/maplibre/maplibre-gl-worker.mjs.gz"),
        true,
    ),
    (
        "maplibre/maplibre-gl.css",
        "text/css; charset=utf-8",
        include_bytes!("../ui/vendor/maplibre/maplibre-gl.css.gz"),
        true,
    ),
    (
        "maplibre/LICENSE.txt",
        "text/plain; charset=utf-8",
        include_bytes!("../ui/vendor/maplibre/LICENSE.txt"),
        false,
    ),
    // terra-draw 1.40.0 and its MapLibre adapter 1.5.0 (MIT), for drawing a record's geometry
    // (#1156); the adapter's import of "terra-draw" points at the file beside it.
    (
        "terra-draw/terra-draw.mjs",
        "text/javascript; charset=utf-8",
        include_bytes!("../ui/vendor/terra-draw/terra-draw.mjs.gz"),
        true,
    ),
    (
        "terra-draw/adapter.mjs",
        "text/javascript; charset=utf-8",
        include_bytes!("../ui/vendor/terra-draw/adapter.mjs.gz"),
        true,
    ),
    (
        "terra-draw/LICENSE",
        "text/plain; charset=utf-8",
        include_bytes!("../ui/vendor/terra-draw/LICENSE"),
        false,
    ),
    (
        "codemirror/codemirror.min.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../ui/vendor/codemirror/codemirror.min.js.gz"),
        true,
    ),
    (
        "codemirror/LICENSES.txt",
        "text/plain; charset=utf-8",
        include_bytes!("../ui/vendor/codemirror/LICENSES.txt"),
        false,
    ),
    (
        "tabulator/tabulator.min.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../ui/vendor/tabulator/tabulator.min.js.gz"),
        true,
    ),
    (
        "tabulator/tabulator.min.css",
        "text/css; charset=utf-8",
        include_bytes!("../ui/vendor/tabulator/tabulator.min.css.gz"),
        true,
    ),
    (
        "tabulator/LICENSE",
        "text/plain; charset=utf-8",
        include_bytes!("../ui/vendor/tabulator/LICENSE"),
        false,
    ),
    // Swagger UI 5.34.0 (Apache-2.0, swagger-ui-dist from npm), for the REST API's docs
    // page (#143); THIRD-PARTY.txt holds the notices of what its bundle includes.
    (
        "swagger-ui/swagger-ui-bundle.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../ui/vendor/swagger-ui/swagger-ui-bundle.js.gz"),
        true,
    ),
    (
        "swagger-ui/swagger-ui.css",
        "text/css; charset=utf-8",
        include_bytes!("../ui/vendor/swagger-ui/swagger-ui.css.gz"),
        true,
    ),
    (
        "swagger-ui/LICENSE",
        "text/plain; charset=utf-8",
        include_bytes!("../ui/vendor/swagger-ui/LICENSE"),
        false,
    ),
    (
        "swagger-ui/NOTICE",
        "text/plain; charset=utf-8",
        include_bytes!("../ui/vendor/swagger-ui/NOTICE"),
        false,
    ),
    (
        "swagger-ui/THIRD-PARTY.txt",
        "text/plain; charset=utf-8",
        include_bytes!("../ui/vendor/swagger-ui/THIRD-PARTY.txt"),
        false,
    ),
];

/// Where the page loads MatGUI from when no `--matgui-url` is given.
fn embedded_base(options: &crate::Options) -> String {
    format!("{}vendor/matgui/", admin_assets(options))
}

fn page(content_type: &str, body: &str) -> Reply {
    let mut reply = Reply::bytes(200, content_type, body.as_bytes().to_vec());
    reply.headers.push(("Cache-Control", "no-cache".to_owned()));
    reply
}

/// Whether the web UI may name dataset or alias `name` to `caller`: always without
/// authentication, else when the caller may list it (read it, or some of its graphs).
fn may_list(state: &State, caller: Option<&crate::auth::Caller>, name: &str) -> bool {
    if state.auth.is_none() {
        return true;
    }
    let Some(caller) = caller else {
        return false;
    };
    let registry = state.registry.read_unpoisoned();
    let target = registry.resolve(name).map(|e| e.name.clone());
    drop(registry);
    let mut names = vec![name];
    if let Some(t) = &target {
        names.push(t);
    }
    crate::may_list(state, Some(caller), &names).is_some()
}

pub(crate) fn serve(
    state: &State,
    request: &Request,
    path: &[&str],
    caller: Option<&crate::auth::Caller>,
) -> Result<Reply, HttpError> {
    let brand = &state.options.branding;
    // The brand's images and settings are public, for the other HTML pages too (#262).
    match path {
        ["config.json"] => {
            let mut config = brand.config_json();
            // It answers without credentials (#262): with authentication, the default dataset
            // and the map views name only datasets the caller may list, so it tells no one
            // the name of a dataset they may not see.
            let private = state.auth.is_some();
            let mut caller = None;
            if let Some(auth) = &state.auth {
                let header = |name: &str| {
                    request
                        .headers()
                        .iter()
                        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
                        .map(|h| h.value.as_str().to_owned())
                };
                let remote = crate::remote_addr(state, request).map(|a| a.ip());
                caller = auth.identify(&header, remote).ok();
                let defaults = &mut config["site"]["defaults"];
                if defaults["dataset"]
                    .as_str()
                    .is_some_and(|d| !may_list(state, caller.as_ref(), d))
                {
                    defaults["dataset"] = serde_json::Value::Null;
                }
                if let Some(views) = defaults["mapViews"].as_object_mut() {
                    views.retain(|name, _| may_list(state, caller.as_ref(), name));
                }
            }
            // The warning over the pages of a licence that ends (enterprise #263): for admins
            // only. A server without any licence shows that on its Server page alone.
            #[cfg(feature = "enterprise")]
            {
                let status = state.options.license_status();
                if let Some(warning) = status.warning().filter(|_| status.word() != "missing")
                    && crate::admin::administers(state, request, caller.as_ref())
                {
                    config["license"] = serde_json::json!({
                        "status": status.word(),
                        "expires": status.license.map(|l| l.expires.to_string()),
                        "warning": warning,
                    });
                }
            }
            if crate::admin::hides_version(state, request, caller.as_ref()) {
                config.as_object_mut().map(|c| c.remove("version"));
            }
            let mut reply = crate::json_reply(200, &config);
            reply.headers.push((
                "Cache-Control",
                if private {
                    "private, no-cache"
                } else {
                    "no-cache"
                }
                .to_owned(),
            ));
            return Ok(reply);
        }
        ["brand", ..] => return brand_file(brand, path),
        _ => {}
    }
    // Without the admin UI (`--ui tools` or `none`) nothing else here answers: the tools app
    // has its own files at `/~/assets/` (#1335).
    if !state.options.ui {
        return Err(HttpError(
            404,
            "The admin UI is turned off (--ui)".to_owned(),
        ));
    }
    // Relative links need the trailing slash.
    if request
        .url()
        .split('?')
        .next()
        .is_some_and(|u| u.ends_with("/ui"))
    {
        let mut reply = Reply::empty(302);
        reply.headers.push(("Location", "/$/ui/".to_owned()));
        return Ok(reply);
    }
    match path {
        []
        | ["index.html"]
        | [
            "datasets" | "query" | "map" | "search" | "explore" | "tasks" | "server" | "workbench"
            | "access" | "shapes" | "import" | "records" | "api" | "graphql",
            ..,
        ] => {
            let base = state
                .options
                .matgui_url
                .as_deref()
                .map(|u| {
                    if u.ends_with('/') {
                        u.to_owned()
                    } else {
                        format!("{u}/")
                    }
                })
                .unwrap_or_else(|| embedded_base(&state.options));
            let topbar = match &brand.name {
                Some(name) => format!("<b>{}</b>", html_attribute(name)),
                None => "<b>TripleTrail</b> server".to_owned(),
            };
            // Only the datasets the caller may list (as in config.json).
            let default_dataset = brand
                .defaults
                .dataset
                .as_deref()
                .filter(|d| may_list(state, caller, d))
                .unwrap_or_default();
            let mut map_views = brand.map_views_json();
            if let Some(views) = map_views.as_object_mut() {
                views.retain(|name, _| may_list(state, caller, name));
            }
            // The operator's text goes in last, so that it is never read as a placeholder.
            let html = INDEX
                .replace("{{MATGUI}}", &html_attribute(&base))
                .replace("{{ASSETS}}", &admin_assets(&state.options))
                // With `--hide-version` the page, which a browser asks for without its key,
                // names none: guide.js asks for it with the key.
                .replace(
                    " {{VERSION}}",
                    if state.options.hide_version {
                        ""
                    } else {
                        concat!(" ", env!("CARGO_PKG_VERSION"))
                    },
                )
                .replace(
                    "{{VERSION}}",
                    if state.options.hide_version {
                        ""
                    } else {
                        env!("CARGO_PKG_VERSION")
                    },
                )
                .replace("{{FAVICON}}", brand.favicon_href())
                .replace("{{BRAND_STYLE}}", &brand.style())
                .replace("{{LOGO}}", &brand.logo_html())
                .replace("{{TOPBAR_NAME}}", &topbar)
                .replace("{{BANNER}}", &brand.banner_html())
                .replace("{{FOOTER}}", &brand.footer_html())
                .replace(
                    "{{SUPPORT}}",
                    &html_attribute(brand.support_url.as_deref().unwrap_or_default()),
                )
                .replace(
                    "{{CONTACT}}",
                    &html_attribute(brand.contact_email.as_deref().unwrap_or_default()),
                )
                .replace("{{DOCS}}", &html_attribute(brand.docs()))
                .replace("{{CUSTOM_CSS}}", brand.css_link())
                .replace("{{MAP_VIEWS}}", &html_attribute(&map_views.to_string()))
                .replace("{{UI_HOME}}", brand.defaults.home.unwrap_or("datasets"))
                .replace(
                    "{{AUTH}}",
                    if state.auth.is_some() {
                        "keys"
                    } else {
                        "token"
                    },
                )
                .replace("{{UI_THEME}}", brand.defaults.theme.unwrap_or("auto"))
                .replace(
                    "{{MAP_VIEW}}",
                    brand.defaults.map_view.as_deref().unwrap_or_default(),
                )
                .replace("{{DEFAULT_DATASET}}", &html_attribute(default_dataset))
                .replace("{{SITE_NAME}}", &html_attribute(brand.name()));
            let mut reply = page("text/html; charset=utf-8", &html);
            reply.headers.push((
                "Content-Security-Policy",
                // The page itself loads nothing from elsewhere but MatGUI; MatGUI's map
                // fetches tiles, and queries may go to any endpoint a user picks.
                "frame-ancestors 'self'; base-uri 'self'; form-action 'self'".to_owned(),
            ));
            reply
                .headers
                .push(("X-Content-Type-Options", "nosniff".to_owned()));
            Ok(reply)
        }
        [folder @ ("core" | "tools" | "admin"), file] => MODULES
            .iter()
            .find(|(d, f, _)| d == folder && f == file)
            .map(|(_, _, text)| page("text/javascript; charset=utf-8", text))
            .ok_or_else(|| HttpError(404, "not found".to_owned())),
        ["app.js"] => Ok(page("text/javascript; charset=utf-8", APP_JS)),
        ["app.css"] => Ok(page("text/css; charset=utf-8", APP_CSS)),
        ["guide.js"] => Ok(page("text/javascript; charset=utf-8", GUIDE_JS)),
        ["workbench.js"] => Ok(page("text/javascript; charset=utf-8", WORKBENCH_JS)),
        ["access.js"] => Ok(page("text/javascript; charset=utf-8", ACCESS_JS)),
        ["search.js"] => Ok(page("text/javascript; charset=utf-8", SEARCH_JS)),
        ["shapes.js"] => Ok(page("text/javascript; charset=utf-8", SHAPES_JS)),
        ["datasets-table.js"] => Ok(page("text/javascript; charset=utf-8", DATASETS_TABLE_JS)),
        ["shapes-draft.js"] => Ok(page("text/javascript; charset=utf-8", SHAPES_DRAFT_JS)),
        ["shapes-lens.js"] => Ok(page("text/javascript; charset=utf-8", SHAPES_LENS_JS)),
        ["shapes-changes.js"] => Ok(page("text/javascript; charset=utf-8", SHAPES_CHANGES_JS)),
        ["shapes-diagram.js"] => Ok(page("text/javascript; charset=utf-8", SHAPES_DIAGRAM_JS)),
        ["shapes-table.js"] => Ok(page("text/javascript; charset=utf-8", SHAPES_TABLE_JS)),
        // The `tts:` vocabulary, which the AI assistant (#146) gives its model.
        ["tts.ttl"] => Ok(page(
            "text/turtle; charset=utf-8",
            tripletrail::shapes::VOCABULARY,
        )),
        ["import.js"] => Ok(page("text/javascript; charset=utf-8", IMPORT_JS)),
        ["records.js"] => Ok(page("text/javascript; charset=utf-8", RECORDS_JS)),
        ["records-edit.js"] => Ok(page("text/javascript; charset=utf-8", RECORDS_EDIT_JS)),
        ["records-grid.js"] => Ok(page("text/javascript; charset=utf-8", RECORDS_GRID_JS)),
        ["records-bulk.js"] => Ok(page("text/javascript; charset=utf-8", RECORDS_BULK_JS)),
        ["records-geometry.js"] => Ok(page("text/javascript; charset=utf-8", RECORDS_GEOMETRY_JS)),
        ["records-import.js"] => Ok(page("text/javascript; charset=utf-8", RECORDS_IMPORT_JS)),
        ["records-column.js"] => Ok(page("text/javascript; charset=utf-8", RECORDS_COLUMN_JS)),
        ["row-rules.js"] => Ok(page("text/javascript; charset=utf-8", ROW_RULES_JS)),
        ["describe-map.js"] => Ok(page("text/javascript; charset=utf-8", DESCRIBE_MAP_JS)),
        ["describe.js"] => Ok(page("text/javascript; charset=utf-8", DESCRIBE_JS)),
        // Behind a proxy under a path (`--base-path`, #588): every page loads it first, and it
        // puts the path in front of the root paths the scripts ask for.
        ["base.js"] => base_js(state),
        // The latest release in it is this one, or the one before a development build.
        ["whats-new.json"] => {
            let hidden = crate::admin::hides_version(state, request, caller);
            let mut reply = page("application/json", if hidden { "[]" } else { WHATS_NEW });
            if state.options.hide_version {
                reply.headers = vec![("Cache-Control", "private, no-cache".to_owned())];
            }
            Ok(reply)
        }
        ["icon.svg"] => Ok(page("image/svg+xml", ICON)),
        ["vendor", folder, name] => {
            let mut reply = vendor(request, folder, name)?;
            // The address is the same in every version (#2430).
            reply.headers.push(("Cache-Control", "no-cache".to_owned()));
            Ok(reply)
        }
        // The files at an address of this version (#2430), so that a browser that kept those of
        // another one asks for these. A page still open from before an upgrade gets the
        // current files too, but does not keep them.
        ["assets", version, file @ ..] if !file.is_empty() => {
            let current = assets_version(&state.options);
            let mut reply = tools_file(request, current, current, file)?;
            reply.headers.push((
                "Cache-Control",
                if *version == current {
                    "public, max-age=31536000, immutable"
                } else {
                    "no-cache"
                }
                .to_owned(),
            ));
            Ok(reply)
        }
        _ => Err(HttpError(404, "No such page".to_owned())),
    }
}

/// A file of the vendor folder (`matgui`, `maplibre/…`): gzipped as kept when the client takes
/// gzip, else unzipped.
fn vendor(request: &Request, folder: &str, name: &str) -> Result<Reply, HttpError> {
    let found = if folder == "matgui" {
        MATGUI.iter().find(|(n, ..)| *n == name)
    } else {
        let path = format!("{folder}/{name}");
        WORKBENCH_VENDOR.iter().find(|(n, ..)| *n == path)
    };
    let Some((_, content_type, bytes, gzipped)) = found else {
        return Err(HttpError(404, format!("No file {folder}/{name}")));
    };
    let accepts_gzip = request_header(request, "Accept-Encoding")
        .is_some_and(|v| v.split(',').any(|e| e.trim().starts_with("gzip")));
    let mut reply = if *gzipped && !accepts_gzip {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(*bytes)
            .read_to_end(&mut out)
            .map_err(|e| HttpError(500, e.to_string()))?;
        Reply::bytes(200, content_type, out)
    } else {
        let mut reply = Reply::bytes(200, content_type, bytes.to_vec());
        if *gzipped {
            reply.headers.push(("Content-Encoding", "gzip".to_owned()));
        }
        reply
    };
    reply.headers.push(("Vary", "Accept-Encoding".to_owned()));
    Ok(reply)
}

/// Where `/` (and a browser opening a dataset's endpoint) goes: the admin UI when it is on,
/// else the tools app (#1334).
pub(crate) fn home(options: &crate::Options) -> &'static str {
    if options.ui { "/$/ui/" } else { "/~/" }
}

/// The tools' pages at `/~/{ds}/{tool}` (#1334).
const TOOLS: [&str; 7] = [
    "search", "map", "explore", "describe", "query", "api", "graphql",
];

/// Where the tools app's files are (#1335): a path of this version and of the files' own
/// digest, so that a browser keeps them for a year and a new build (a release, or a
/// development build that changed them under the same version) is new paths.
pub(crate) fn tools_assets(options: &crate::Options) -> String {
    format!("/~/assets/{}/", assets_version(options))
}

/// Where the admin UI's vendor files and the describe pages' scripts are (#2430): a path of this
/// version, as [`tools_assets`] is.
pub(crate) fn admin_assets(options: &crate::Options) -> String {
    format!("/$/ui/assets/{}/", assets_version(options))
}

/// Where the scripts of a describe page are: the tools app's files when it is served (#1335),
/// else the admin UI's.
pub(crate) fn page_scripts(options: &crate::Options) -> String {
    if options.tools {
        tools_assets(options)
    } else {
        admin_assets(options)
    }
}

/// `{version}-{digest}`: the crate's version and the first 12 hex digits of the SHA-256 of
/// every file the tools app serves, made once. The digest alone with `--hide-version`.
fn assets_version(options: &crate::Options) -> &'static str {
    let id = files_id();
    if options.hide_version {
        id.rsplit_once('-').map_or(id, |(_, digest)| digest)
    } else {
        id
    }
}

fn files_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let mut all: Vec<u8> = Vec::new();
        for (_, _, text) in MODULES {
            all.extend_from_slice(text.as_bytes());
        }
        for text in [THEME_JS, DESCRIBE_JS, DESCRIBE_MAP_JS, APP_CSS, ICON] {
            all.extend_from_slice(text.as_bytes());
        }
        for (name, _, bytes, _) in MATGUI.iter().chain(WORKBENCH_VENDOR) {
            all.extend_from_slice(name.as_bytes());
            all.extend_from_slice(bytes);
        }
        let digest = crate::auth::to_hex(&crate::auth::sha256(&all));
        format!("{}-{}", env!("CARGO_PKG_VERSION"), &digest[..12])
    })
}

/// The tools app at `/~/` (#1334): its start page and `/~/{ds}/{tool}`, one shell page that
/// runs the tools of `ui/tools/` with a context of its own; its files at
/// `/~/assets/{version}/` (#1335), `base.js`, the brand's images and its public config. A
/// dataset that does not exist and one the caller may not read answer the same page, so the
/// app tells nothing of the second. `identified` is false for a caller whose credentials,
/// if any, were not accepted: the app answers them as one who may read nothing.
pub(crate) fn tools(
    state: &State,
    request: &Request,
    path: &[&str],
    method: &tiny_http::Method,
    caller: Option<&crate::auth::Caller>,
    identified: bool,
) -> Result<Reply, HttpError> {
    if !state.options.tools {
        return Err(HttpError(
            404,
            "The tools app is turned off (--ui)".to_owned(),
        ));
    }
    if !matches!(method, tiny_http::Method::Get | tiny_http::Method::Head) {
        return Err(HttpError(405, format!("{method} is not allowed here")));
    }
    // Relative links need the trailing slash.
    if path.is_empty()
        && request
            .url()
            .split('?')
            .next()
            .is_some_and(|u| u.ends_with("/~"))
    {
        let mut reply = Reply::empty(302);
        reply.headers.push(("Location", "/~/".to_owned()));
        return Ok(reply);
    }
    let may_read = |names: &[&str]| identified && crate::may_list(state, caller, names).is_some();
    let shown = &state.options.tools_config;
    // A dataset the app lists (`--tools-config`, #45) and the caller may read.
    let readable = |ds: &str| {
        let registry = state.registry.read_unpoisoned();
        shown.shows(ds)
            && registry
                .resolve(ds)
                .is_some_and(|entry| may_read(&[ds, &entry.name]))
    };
    match path {
        ["assets", version, file @ ..] if !file.is_empty() => {
            let mut reply = tools_file(request, assets_version(&state.options), version, file)?;
            reply.headers.push((
                "Cache-Control",
                "public, max-age=31536000, immutable".to_owned(),
            ));
            reply
                .headers
                .push(("X-Content-Type-Options", "nosniff".to_owned()));
            Ok(reply)
        }
        // The base path (#588), which a restart may change: asked again each time.
        ["base.js"] => base_js(state),
        // The brand's files: the tools app's own (`--tools-config`, #45) over the server's.
        ["brand", "favicon" | "logo" | "logo-dark" | "custom.css"] => {
            brand_file(state.options.tools_brand(), path)
        }
        ["config.json"] => {
            let registry = state.registry.read_unpoisoned();
            let mut datasets: Vec<serde_json::Value> = Vec::new();
            for (name, entry) in &registry.datasets {
                if shown.shows(name) && may_read(&[name]) {
                    datasets.push(serde_json::json!({
                        "name": name,
                        "alias": false,
                        "mode": entry.mode.as_str(),
                        "tools": shown.tools_of(name),
                        "alone": shown.alone(name),
                        "profile": shown.profile_of(name),
                    }));
                }
            }
            for (name, alias) in &registry.aliases {
                let target = registry.datasets.get(&alias.target);
                if shown.shows(name) && may_read(&[name, &alias.target]) {
                    datasets.push(serde_json::json!({
                        "name": name,
                        "alias": true,
                        "target": alias.target,
                        "mode": target.map(|e| e.mode.as_str()),
                        "tools": shown.tools_of(name),
                        "alone": shown.alone(name),
                        "profile": shown.profile_of(name),
                    }));
                }
            }
            drop(registry);
            // In the file's order, else by name.
            let name = |d: &serde_json::Value| d["name"].as_str().unwrap_or_default().to_owned();
            datasets.sort_by_key(|d| (shown.rank(&name(d)), name(d)));
            let brand = state.options.tools_brand();
            let default = shown
                .default
                .as_deref()
                .or(brand.defaults.dataset.as_deref())
                // The shared app never opens on an app of its own (#1376).
                .filter(|d| !shown.alone(d))
                .filter(|d| datasets.iter().any(|x| x["name"] == *d));
            let mut config = serde_json::json!({
                "api": crate::tools_config::API_VERSION,
                "version": env!("CARGO_PKG_VERSION"),
                "site": {
                    "title": brand.name(),
                    "footer": brand.footer,
                    "links": brand.links.iter().map(|(label, url)| {
                        serde_json::json!({"label": label, "url": url})
                    }).collect::<Vec<_>>(),
                },
                "default": default,
                // `--map-view NAME=…` of the datasets listed here only.
                "mapViews": brand
                    .defaults
                    .map_views
                    .iter()
                    .filter(|(n, _)| datasets.iter().any(|x| x["name"] == n.as_str()))
                    .map(|(n, v)| (n.clone(), serde_json::Value::from(v.clone())))
                    .collect::<serde_json::Map<_, _>>(),
                "assets": tools_assets(&state.options),
                "admin": state.options.ui,
                // Whether the request's credentials named someone (#44): the app's key
                // check, since a key that is not accepted gets an empty list, not a 401.
                "signedIn": identified && caller.is_some_and(|c| c.agent.is_some()),
                "datasets": datasets,
            });
            if crate::admin::hides_version(state, request, caller.filter(|_| identified)) {
                config.as_object_mut().map(|c| c.remove("version"));
            }
            if let Some(basemaps) = shown.basemaps_json() {
                config["basemaps"] = basemaps;
            }
            // The server's own base maps (`--map-tiles`, `--map-basemap`), as the Map page's
            // style lists them: the backgrounds the Query page's Geo tab offers when the tools
            // configuration names none, the ones the app's CSP lets it load (#1439).
            config["serverBasemaps"] = crate::tiles::basemaps(
                state.options.map_tiles.as_deref(),
                state.options.map_attribution.as_deref(),
                &state.options.map_basemaps,
            );
            // Browser sign-in with single sign-on (enterprise#15): the app's sign-in goes
            // through it, and a session signs out at `/$/sso/logout`.
            #[cfg(feature = "enterprise")]
            if let Some(sign_in) = state.auth.as_ref().and_then(|a| a.browser_sign_in()) {
                config["signIn"] = sign_in
                    .choices()
                    .iter()
                    .map(|c| {
                        serde_json::json!({
                            "name": c.name,
                            "login": format!("/$/sso/login?issuer={}", c.index),
                        })
                    })
                    .collect();
                config["signOut"] = "/$/sso/logout".into();
                // Without anonymous reading, a page loaded again after Sign out would sign in
                // again at once: the app shows its signed-out page instead (enterprise#200).
                config["anonymous"] = state.auth.as_ref().is_some_and(|a| a.anonymous()).into();
                config["session"] = (identified
                    && caller.is_some_and(|c| c.method == crate::auth::Method::Session))
                .into();
            }
            let mut reply = crate::json_reply(200, &config);
            // What the caller may read: never kept for another.
            reply
                .headers
                .push(("Cache-Control", "private, no-cache".to_owned()));
            Ok(reply)
        }
        [] | ["index.html"] => Ok(tools_page(state, request, 200, false)),
        [ds] => {
            if !readable(ds) {
                return Ok(tools_page(state, request, 404, true));
            }
            // Its first tool: Search unless the file leaves it out.
            let first = shown.tools_of(ds).first().copied().unwrap_or("search");
            let mut reply = Reply::empty(302);
            reply.headers.push(("Location", format!("/~/{ds}/{first}")));
            Ok(reply)
        }
        [ds, tool] if TOOLS.contains(tool) => {
            if readable(ds) && shown.tools_of(ds).contains(tool) {
                Ok(tools_page(state, request, 200, false))
            } else {
                Ok(tools_page(state, request, 404, true))
            }
        }
        _ => Ok(tools_page(state, request, 404, true)),
    }
}

/// The brand's files (#262): the style sheet (`--ui-css`) and the images, as files or a
/// redirect to their URL; the server's icon when there is no favicon.
fn brand_file(brand: &Branding, path: &[&str]) -> Result<Reply, HttpError> {
    match path {
        ["brand", "custom.css"] => match &brand.css {
            Some(css) => {
                let mut reply = page("text/css; charset=utf-8", css);
                reply.headers.push(("Cache-Control", "no-cache".to_owned()));
                reply
                    .headers
                    .push(("X-Content-Type-Options", "nosniff".to_owned()));
                Ok(reply)
            }
            None => Err(HttpError(404, "No --ui-css stylesheet".to_owned())),
        },
        ["brand", which] => {
            match brand.image(which) {
                Some(Image::File {
                    content_type,
                    bytes,
                }) => {
                    let mut reply = Reply::bytes(200, content_type, bytes.clone());
                    reply.headers.push(("Cache-Control", "no-cache".to_owned()));
                    reply
                        .headers
                        .push(("X-Content-Type-Options", "nosniff".to_owned()));
                    // An SVG opened on its own runs no script.
                    reply.headers.push((
                        "Content-Security-Policy",
                        "default-src 'none'; style-src 'unsafe-inline'; sandbox".to_owned(),
                    ));
                    Ok(reply)
                }
                Some(Image::Url(url)) => {
                    let mut reply = Reply::empty(302);
                    reply.headers.push(("Location", url.clone()));
                    Ok(reply)
                }
                None if *which == "favicon" => Ok(page("image/svg+xml", ICON)),
                None => Err(HttpError(404, format!("No brand image {which}"))),
            }
        }
        _ => Err(HttpError(404, "Not found".to_owned())),
    }
}

/// `base.js` with the server's base path (`--base-path`, #588).
fn base_js(state: &State) -> Result<Reply, HttpError> {
    Ok(page(
        "text/javascript; charset=utf-8",
        &BASE_JS.replacen(
            "const BASE = \"\";",
            &format!(
                "const BASE = {};",
                serde_json::to_string(&state.options.base_path)
                    .map_err(|e| HttpError(500, e.to_string()))?
            ),
            1,
        ),
    ))
}

/// A file of the tools app at `/~/assets/{version}/…` (#1335): the core and the tools as ES
/// modules, the style sheet, the describe pages' scripts and the vendor files (MapLibre,
/// MatGUI). Another build's path is a 404: its files are not this binary's.
fn tools_file(
    request: &Request,
    current: &str,
    version: &str,
    file: &[&str],
) -> Result<Reply, HttpError> {
    if version != current {
        return Err(HttpError(
            404,
            format!("This server serves the files of {current}"),
        ));
    }
    let js = |text: &str| {
        Ok(Reply::bytes(
            200,
            "text/javascript; charset=utf-8",
            text.as_bytes().to_vec(),
        ))
    };
    match file {
        ["tools", "theme.js"] => js(THEME_JS),
        [folder @ ("core" | "tools"), name] => MODULES
            .iter()
            .find(|(d, f, _)| d == folder && f == name)
            .map(|(_, _, text)| {
                Reply::bytes(
                    200,
                    "text/javascript; charset=utf-8",
                    text.as_bytes().to_vec(),
                )
            })
            .ok_or_else(|| HttpError(404, "not found".to_owned())),
        ["describe.js"] => js(DESCRIBE_JS),
        ["describe-map.js"] => js(DESCRIBE_MAP_JS),
        ["app.css"] => Ok(Reply::bytes(
            200,
            "text/css; charset=utf-8",
            APP_CSS.as_bytes().to_vec(),
        )),
        ["icon.svg"] => Ok(Reply::bytes(200, "image/svg+xml", ICON.as_bytes().to_vec())),
        ["vendor", folder, name] => vendor(request, folder, name),
        _ => Err(HttpError(404, "No such file".to_owned())),
    }
}

/// The origin of a URL for a CSP source (`https://cdn.example`), or None for a path.
fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    Some(format!("{}://{host}", scheme.to_ascii_lowercase()))
}

/// The tools app's `Content-Security-Policy` (#1335): everything from the server itself, with
/// the base maps' tile hosts (`--map-tiles`, `--map-basemap`) for images and fetches, the
/// brand's image hosts, and MatGUI's host when `--matgui-url` names one. Styles may be inline
/// (MatGUI, MapLibre and the brand's colour set them); MapLibre's workers come from `blob:`.
fn tools_csp(options: &crate::Options) -> String {
    let mut tiles: Vec<String> = options
        .map_tiles
        .iter()
        .chain(options.map_basemaps.iter().map(|b| &b.tiles))
        .chain(
            options
                .tools_config
                .basemaps
                .iter()
                .flatten()
                .map(|b| &b.tiles),
        )
        .filter_map(|t| crate::tile_origin(t))
        .collect();
    tiles.sort();
    tiles.dedup();
    let tiles: String = tiles.iter().map(|t| format!(" {t}")).collect();
    let matgui = options
        .matgui_url
        .as_deref()
        .and_then(origin_of)
        .map(|o| format!(" {o}"))
        .unwrap_or_default();
    let images = options.tools_brand().image_origins();
    format!(
        "default-src 'self'; script-src 'self'{matgui}; style-src 'self' 'unsafe-inline'{matgui}; \
         font-src 'self' data:{matgui}; img-src 'self' data: blob:{tiles}{images}; \
         connect-src 'self'{tiles}; worker-src 'self' blob:; frame-src 'self'; \
         object-src 'none'; {ancestors}; base-uri 'self'; form-action 'self'",
        ancestors = crate::frame_ancestors(options)
    )
}

/// `html` with the brand's images and style sheet, and the icon, at the tools app's own paths
/// (#1335): a page of the app asks for nothing under `/$/`.
pub(crate) fn tools_brand_paths(html: &str, assets: &str) -> String {
    html.replace("\"/$/ui/brand/", "\"/~/brand/")
        .replace("\"/$/ui/icon.svg\"", &format!("\"{assets}icon.svg\""))
}

/// The tools app's page; with `missing`, its "not found or not for you" state (status 404),
/// which names nothing that was asked. Its `ETag` changes with the page (the version, the
/// server's options), so a browser asks again cheaply.
fn tools_page(state: &State, request: &Request, status: u16, missing: bool) -> Reply {
    tools_page_with(
        state,
        request,
        status,
        if missing { " data-missing" } else { "" },
    )
}

/// The tools app's describe page for a resource, served at the resource's own IRI (#43):
/// the shell opens its describe tool for `iri` in `dataset` and leaves the address alone.
pub(crate) fn tools_describe_in_place(
    state: &State,
    request: &Request,
    dataset: &str,
    iri: &str,
) -> Reply {
    let attrs = format!(
        " data-describe-dataset=\"{}\" data-describe-iri=\"{}\"",
        html_attribute(dataset),
        html_attribute(iri)
    );
    let mut reply = tools_page_with(state, request, 200, &attrs);
    reply.headers.push(("Vary", "Accept".to_owned()));
    reply
}

fn tools_page_with(state: &State, request: &Request, status: u16, attrs: &str) -> Reply {
    let html = tools_html(&state.options, attrs);
    let digest = crate::auth::to_hex(&crate::auth::sha256(html.as_bytes()));
    let etag = format!("\"{}-{}\"", status, &digest[..20]);
    let mut reply = if request_header(request, "If-None-Match")
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag || t.trim() == "*"))
    {
        let mut reply = Reply::empty(304);
        reply.content_type = None;
        reply
    } else {
        let mut reply = page("text/html; charset=utf-8", &html);
        reply.status = status;
        reply
    };
    reply.headers.push(("ETag", etag));
    reply
        .headers
        .push(("Content-Security-Policy", tools_csp(&state.options)));
    reply
        .headers
        .push(("X-Content-Type-Options", "nosniff".to_owned()));
    reply
        .headers
        .push(("Referrer-Policy", "same-origin".to_owned()));
    reply
}

/// The tools app's page for the server's options; `attrs` go on its root element.
fn tools_html(options: &crate::Options, attrs: &str) -> String {
    let brand = options.tools_brand();
    let assets = tools_assets(options);
    let matgui = options
        .matgui_url
        .as_deref()
        .map(|u| {
            if u.ends_with('/') {
                u.to_owned()
            } else {
                format!("{u}/")
            }
        })
        .unwrap_or_else(|| format!("{assets}vendor/matgui/"));
    let topbar = match &brand.name {
        Some(name) => format!("<b>{}</b>", html_attribute(name)),
        None => "<b>TripleTrail</b>".to_owned(),
    };
    let html = TOOLS_HTML
        .replace("{{MATGUI}}", &html_attribute(&matgui))
        .replace("{{FAVICON}}", brand.favicon_href())
        .replace("{{BRAND_STYLE}}", &brand.style())
        .replace("{{LOGO}}", &brand.logo_html())
        .replace("{{TOPBAR_NAME}}", &topbar)
        .replace("{{BANNER}}", &brand.banner_html())
        .replace("{{FOOTER}}", &brand.footer_html())
        .replace("{{DOCS}}", &html_attribute(brand.docs()))
        .replace("{{CUSTOM_CSS}}", brand.css_link())
        .replace("{{MAP_VIEWS}}", "{}")
        .replace("{{UI_THEME}}", brand.defaults.theme.unwrap_or("auto"))
        .replace(
            "{{MAP_VIEW}}",
            brand.defaults.map_view.as_deref().unwrap_or_default(),
        )
        .replace(
            // The datasets' names come from the config, filtered to what the caller may
            // read: the page, the same for everyone, names none (#45).
            "{{DEFAULT_DATASET}}",
            "",
        )
        .replace("{{ADMIN}}", if options.ui { "/$/ui/" } else { "" })
        .replace("{{ASSETS}}", &assets)
        .replace("{{MISSING}}", attrs)
        .replace("{{SITE_NAME}}", &html_attribute(brand.name()));
    tools_brand_paths(&html, &assets)
}

/// The version of what the tools app asks of the server (#47): the paths, `/~/config.json`
/// and the answers it reads. A static bundle of the tools (`tripletrail tools-bundle`)
/// carries the one it was made with, and says so when the server's differs. Raised when a
/// change to the server would break an older bundle.
pub const TOOLS_API: u32 = crate::tools_config::API_VERSION;

/// Writes the tools app as static files into `dir` (#47), for any web server: `index.html`
/// and `404.html` (the same page, for the deep links of a static host), `boot.js` (which
/// sends the app's requests to the server), `config.json` naming the server (`endpoint`),
/// and the app's files under `assets/{version}-{digest}/`, MatGUI unpacked. `base_path` is
/// the path the files are served under (`/` or `/tools`). Returns the files written.
pub fn write_tools_bundle(
    dir: &std::path::Path,
    endpoint: &str,
    base_path: &str,
) -> std::io::Result<Vec<std::path::PathBuf>> {
    let base = base_path.trim_end_matches('/');
    if !(base.is_empty() || base.starts_with('/'))
        || base.contains(['"', '\'', '<', '>', '\\', ' ', '?', '#'])
    {
        return Err(std::io::Error::other(format!(
            "--base-path takes a path such as /tools, not {base_path:?}"
        )));
    }
    let version = files_id();
    let assets = format!("assets/{version}/");
    let mut written = Vec::new();
    let mut put = |name: &str, bytes: &[u8]| -> std::io::Result<()> {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, bytes)?;
        written.push(path);
        Ok(())
    };
    for (folder, name, text) in MODULES {
        put(&format!("{assets}{folder}/{name}"), text.as_bytes())?;
    }
    put(&format!("{assets}tools/theme.js"), THEME_JS.as_bytes())?;
    put(&format!("{assets}describe.js"), DESCRIBE_JS.as_bytes())?;
    put(
        &format!("{assets}describe-map.js"),
        DESCRIBE_MAP_JS.as_bytes(),
    )?;
    put(&format!("{assets}app.css"), APP_CSS.as_bytes())?;
    put(&format!("{assets}icon.svg"), ICON.as_bytes())?;
    let vendored = MATGUI
        .iter()
        .map(|(name, _, bytes, gz)| (format!("matgui/{name}"), *bytes, *gz))
        .chain(
            WORKBENCH_VENDOR
                .iter()
                .map(|(name, _, bytes, gz)| ((*name).to_owned(), *bytes, *gz)),
        );
    for (name, bytes, gzipped) in vendored {
        let mut out = Vec::new();
        if gzipped {
            flate2::read::GzDecoder::new(bytes).read_to_end(&mut out)?;
        } else {
            out.extend_from_slice(bytes);
        }
        put(&format!("{assets}vendor/{name}"), &out)?;
    }
    // The page: the server's, with no admin UI, whose files and boot script are the bundle's.
    let options = crate::Options {
        ui: false,
        tools: true,
        ..crate::Options::default()
    };
    let html = tools_html(&options, "")
        .replace("\"/~/assets/", &format!("\"{base}/assets/"))
        .replace("\"/~/base.js\"", &format!("\"{base}/boot.js\""));
    put("index.html", html.as_bytes())?;
    put("404.html", html.as_bytes())?;
    let json = |v: &str| serde_json::to_string(v).map_err(std::io::Error::other);
    let boot = BOOT_JS
        .replacen(
            "const BASE = \"\";",
            &format!("const BASE = {};", json(base)?),
            1,
        )
        .replacen(
            "const TOOLS_API = 0;",
            &format!("const TOOLS_API = {TOOLS_API};"),
            1,
        )
        .replacen(
            "const VERSION = \"\";",
            &format!("const VERSION = {};", json(env!("CARGO_PKG_VERSION"))?),
            1,
        );
    put("boot.js", boot.as_bytes())?;
    let config = serde_json::json!({
        "endpoint": endpoint,
        "version": env!("CARGO_PKG_VERSION"),
        "api": TOOLS_API,
    });
    put(
        "config.json",
        format!(
            "{}\n",
            serde_json::to_string_pretty(&config).map_err(std::io::Error::other)?
        )
        .as_bytes(),
    )?;
    Ok(written)
}

fn html_attribute(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    /// A merge left in a page or script would break the whole UI, which the HTTP tests (looking
    /// for strings) would not notice.
    #[test]
    fn no_merge_conflict_markers() {
        for (name, text) in [
            ("index.html", super::INDEX),
            ("app.js", super::APP_JS),
            ("app.css", super::APP_CSS),
            ("guide.js", super::GUIDE_JS),
            ("workbench.js", super::WORKBENCH_JS),
            ("access.js", super::ACCESS_JS),
            ("describe-map.js", super::DESCRIBE_MAP_JS),
            ("describe.js", super::DESCRIBE_JS),
            ("map.js", super::MAP_JS),
            ("map-tools.js", super::MAP_TOOLS_JS),
            ("map-ogc.js", super::MAP_OGC_JS),
            ("map-context.js", super::MAP_CONTEXT_JS),
            ("map-refresh.js", super::MAP_REFRESH_JS),
            ("map-share.js", super::MAP_SHARE_JS),
            ("map-overview.js", super::MAP_OVERVIEW_JS),
            ("search.js", super::SEARCH_JS),
            ("shapes.js", super::SHAPES_JS),
            ("datasets-table.js", super::DATASETS_TABLE_JS),
            ("shapes-draft.js", super::SHAPES_DRAFT_JS),
            ("shapes-lens.js", super::SHAPES_LENS_JS),
            ("shapes-changes.js", super::SHAPES_CHANGES_JS),
            ("shapes-diagram.js", super::SHAPES_DIAGRAM_JS),
            ("shapes-table.js", super::SHAPES_TABLE_JS),
            ("explore.js", super::EXPLORE_JS),
            ("ai.js", super::AI_JS),
            ("builder.js", super::BUILDER_JS),
            ("search-facets.js", super::SEARCH_FACETS_JS),
            ("search-map.js", super::SEARCH_MAP_JS),
            ("search-near.js", super::SEARCH_NEAR_JS),
            ("search-sort.js", super::SEARCH_SORT_JS),
            ("search-where.js", super::SEARCH_WHERE_JS),
            ("import.js", super::IMPORT_JS),
            ("records.js", super::RECORDS_JS),
            ("records-edit.js", super::RECORDS_EDIT_JS),
            ("records-grid.js", super::RECORDS_GRID_JS),
            ("records-bulk.js", super::RECORDS_BULK_JS),
            ("records-geometry.js", super::RECORDS_GEOMETRY_JS),
            ("records-import.js", super::RECORDS_IMPORT_JS),
            ("records-column.js", super::RECORDS_COLUMN_JS),
            ("forms.js", super::FORMS_JS),
            ("row-rules.js", super::ROW_RULES_JS),
            ("base.js", super::BASE_JS),
            ("context.js", super::CONTEXT_JS),
            ("kit.js", super::KIT_JS),
            ("query.js", super::QUERY_JS),
            ("modules.js", super::MODULES_JS),
            ("text.js", super::TEXT_JS),
            ("wkt.js", super::WKT_JS),
            ("tools/index.html", super::TOOLS_HTML),
            ("shell.js", super::SHELL_JS),
            ("sign-in.js", super::SIGN_IN_JS),
            ("theme.js", super::THEME_JS),
            ("whats-new.json", super::WHATS_NEW),
        ] {
            for marker in ["<<<<<<< ", "=======\n", ">>>>>>> "] {
                assert!(
                    !text.lines().any(|l| format!("{l}\n").starts_with(marker)),
                    "{name} has a merge conflict marker {marker:?}"
                );
            }
        }
    }
}
