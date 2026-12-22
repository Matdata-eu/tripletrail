//! The tools app's configuration (#45): `--tools-config tools.yaml` (or `tools-config:` in the
//! configuration file). What the tools app at `/~/` shows: its title, logo, accent colour,
//! footer and links; which datasets it lists, in what order, and which tools each has; the
//! dataset it opens on; and the base maps of its map. It is presentation, not access control:
//! a dataset left out of the app is still read through its own endpoints by whoever may.
//!
//! ```yaml
//! title: Rail network
//! logo: https://example.org/logo.svg
//! accent: "#0b5394"
//! footer: © Example Rail
//! links:
//!   - label: Privacy
//!     url: https://example.org/privacy
//! datasets:
//!   - name: network
//!     tools: [search, map, describe, explore]
//!   - rinf
//!   - name: rail
//!     alone: true
//! default: network
//! basemaps:
//!   - title: OpenStreetMap
//!     tiles: https://tile.openstreetmap.org/{z}/{x}/{y}.png
//!     attribution: © OpenStreetMap contributors
//! ```
//!
//! A dataset with `alone: true` (#1376) is an app of its own at `/~/{ds}/`: no dataset picker,
//! no link to another dataset, and the shared app does not list it.
//!
//! `profile: <IRI>` (#1401), at the top level or on a dataset (which wins), is the shapes profile
//! the tools read that dataset with: every request they make to `/{ds}/…` carries `profile=`.
//! Whether the dataset's shapes know it is checked per request (an unknown one answers 400).
//!
//! Every value is text, or a checked `http(s)` URL: never HTML.

use crate::Basemap;
use crate::branding::{Branding, Image, checked_url, one_line, parse_color};
use serde_json::{Value, json};
use yaml_rust2::{Yaml, YamlLoader};

/// The tools of a dataset in the app, in the order of its header.
pub(crate) const TOOLS: [&str; 7] = [
    "search", "map", "explore", "describe", "query", "api", "graphql",
];

/// The version of the app's `config.json`, for a client that reads it: a static bundle of the
/// tools (#47) checks it as `ui::TOOLS_API`.
pub(crate) const API_VERSION: u32 = 1;

/// One dataset the app lists, and the tools it has there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolsDataset {
    pub name: String,
    pub tools: Vec<&'static str>,
    /// An app of its own (#1376): no picker, and the shared app leaves it out of its lists.
    pub alone: bool,
    /// The shapes profile the tools read it with (#1401), over the app's.
    pub profile: Option<String>,
}

/// The tools app's configuration; the default shows every dataset with every tool and the
/// server's own branding and base maps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolsConfig {
    /// The server's branding with the file's title, logo, accent, footer and links over it,
    /// when the file sets any of them.
    pub(crate) branding: Option<Branding>,
    /// The datasets listed, in order; every one the caller may read when `None`.
    pub(crate) datasets: Option<Vec<ToolsDataset>>,
    /// The dataset the app opens on, over `--default-dataset`.
    pub(crate) default: Option<String>,
    /// The base maps of the map, in place of `--map-tiles` and `--map-basemap`.
    pub(crate) basemaps: Option<Vec<Basemap>>,
    /// The shapes profile the tools read every dataset with (#1401), unless the dataset names one.
    pub(crate) profile: Option<String>,
}

const KEYS: [&str; 9] = [
    "title", "logo", "accent", "footer", "links", "datasets", "default", "basemaps", "profile",
];

impl ToolsConfig {
    /// Reads `text` (YAML, or JSON), over the server's `branding`.
    pub fn parse(text: &str, branding: &Branding) -> Result<ToolsConfig, String> {
        let docs = YamlLoader::load_from_str(text).map_err(|e| format!("--tools-config: {e}"))?;
        let doc = docs.into_iter().next().unwrap_or(Yaml::Null);
        let map = match doc {
            Yaml::Hash(map) => map,
            Yaml::Null => return Ok(ToolsConfig::default()),
            _ => return Err("--tools-config: the file is a map, such as \"title: Rail\"".into()),
        };
        for key in map.keys() {
            match key.as_str() {
                Some(k) if KEYS.contains(&k) => {}
                _ => {
                    return Err(format!(
                        "--tools-config: unknown key {}; the keys are title, logo, accent, \
                         footer, links, datasets, default, basemaps and profile",
                        yaml_text(key)
                    ));
                }
            }
        }
        let get = |k: &str| map.get(&Yaml::String(k.to_owned()));
        let text = |k: &str, max: usize| -> Result<Option<String>, String> {
            match get(k) {
                None | Some(Yaml::Null) => Ok(None),
                Some(Yaml::String(s)) => {
                    one_line(&format!("--tools-config: {k}"), s.trim(), max).map(Some)
                }
                Some(_) => Err(format!("--tools-config: {k} is text")),
            }
        };
        let mut brand = branding.clone();
        let mut branded = false;
        if let Some(title) = text("title", 80)? {
            brand.name = Some(title);
            branded = true;
        }
        if let Some(logo) = text("logo", 2000)? {
            brand.logo = Some(Image::Url(checked_url("--tools-config: logo", &logo)?));
            brand.logo_dark = None;
            branded = true;
        }
        if let Some(accent) = text("accent", 20)? {
            brand.color = Some(
                parse_color(&accent)
                    .map_err(|e| e.replace("--site-color", "--tools-config: accent"))?,
            );
            branded = true;
        }
        if let Some(footer) = text("footer", 200)? {
            brand.footer = Some(footer);
            branded = true;
        }
        if let Some(links) = get("links") {
            brand.links = links_of(links)?;
            branded = true;
        }
        let datasets = get("datasets").map(datasets_of).transpose()?;
        let default = text("default", 200)?;
        if let (Some(d), Some(list)) = (&default, &datasets)
            && !list.iter().any(|x| &x.name == d)
        {
            return Err(format!(
                "--tools-config: default {d} is not one of the datasets listed"
            ));
        }
        if let (Some(d), Some(list)) = (&default, &datasets)
            && list.iter().any(|x| &x.name == d && x.alone)
        {
            return Err(format!(
                "--tools-config: default {d} has an app of its own (alone: true)"
            ));
        }
        let basemaps = get("basemaps").map(basemaps_of).transpose()?;
        let profile = get("profile")
            .map(|v| profile_of("profile", v))
            .transpose()?;
        Ok(ToolsConfig {
            branding: branded.then_some(brand),
            datasets,
            default,
            basemaps,
            profile,
        })
    }

    /// Whether the app lists dataset `name`.
    pub(crate) fn shows(&self, name: &str) -> bool {
        self.datasets
            .as_ref()
            .is_none_or(|list| list.iter().any(|d| d.name == name))
    }

    /// The tools dataset `name` has in the app: every tool unless the file names them.
    pub(crate) fn tools_of(&self, name: &str) -> Vec<&'static str> {
        match &self.datasets {
            None => TOOLS.to_vec(),
            Some(list) => list
                .iter()
                .find(|d| d.name == name)
                .map(|d| d.tools.clone())
                .unwrap_or_default(),
        }
    }

    /// Whether dataset `name` is an app of its own (#1376): `alone: true` in the file.
    pub(crate) fn alone(&self, name: &str) -> bool {
        self.datasets
            .as_ref()
            .is_some_and(|list| list.iter().any(|d| d.name == name && d.alone))
    }

    /// The shapes profile the tools read dataset `name` with (#1401): its own, else the app's.
    pub(crate) fn profile_of(&self, name: &str) -> Option<&str> {
        self.datasets
            .as_ref()
            .and_then(|list| list.iter().find(|d| d.name == name))
            .and_then(|d| d.profile.as_deref())
            .or(self.profile.as_deref())
    }

    /// Where dataset `name` is in the file's list (for the app's order), last when not named.
    pub(crate) fn rank(&self, name: &str) -> usize {
        self.datasets
            .as_ref()
            .and_then(|list| list.iter().position(|d| d.name == name))
            .unwrap_or(usize::MAX)
    }

    /// The base maps as the Map page's style lists them (`tripletrail:basemaps`).
    pub(crate) fn basemaps_json(&self) -> Option<Value> {
        self.basemaps.as_ref().map(|list| {
            Value::Array(
                list.iter()
                    .enumerate()
                    .map(|(i, b)| {
                        json!({
                            "key": if i == 0 { "map".to_owned() } else { format!("tools-{i}") },
                            "title": b.title,
                            "tiles": b.tiles,
                            "attribution": b.attribution,
                            "maxzoom": b.maxzoom,
                        })
                    })
                    .collect(),
            )
        })
    }
}

/// A shapes profile: one absolute IRI (#1401).
fn profile_of(what: &str, v: &Yaml) -> Result<String, String> {
    let iri = v.as_str().map(str::trim).unwrap_or_default();
    tripletrail::oxigraph::model::NamedNode::new(iri)
        .map(|n| n.into_string())
        .map_err(|_| {
            format!(
                "--tools-config: {what} must be an absolute IRI, not {}",
                yaml_text(v)
            )
        })
}

/// `v` as an error message shows it: a string quoted, another scalar as written, and what a
/// list or a map is (#1421).
fn yaml_text(v: &Yaml) -> String {
    match v {
        Yaml::String(s) => format!("{s:?}"),
        Yaml::Integer(n) => n.to_string(),
        Yaml::Real(r) => r.clone(),
        Yaml::Boolean(b) => b.to_string(),
        Yaml::Null | Yaml::BadValue => "nothing".to_owned(),
        Yaml::Array(_) => "a list".to_owned(),
        Yaml::Hash(_) => "a map".to_owned(),
        Yaml::Alias(_) => "an alias".to_owned(),
    }
}

fn links_of(v: &Yaml) -> Result<Vec<(String, String)>, String> {
    let Yaml::Array(list) = v else {
        return Err("--tools-config: links is a list of {label, url}".into());
    };
    list.iter()
        .map(|l| {
            let field = |k: &str| l[k].as_str().map(str::trim).unwrap_or_default();
            if !matches!(l, Yaml::Hash(_)) {
                return Err("--tools-config: each link is {label, url}".to_owned());
            }
            Ok((
                one_line("--tools-config: a link's label", field("label"), 40)?,
                checked_url("--tools-config: a link's url", field("url"))?,
            ))
        })
        .collect()
}

fn datasets_of(v: &Yaml) -> Result<Vec<ToolsDataset>, String> {
    let Yaml::Array(list) = v else {
        return Err(
            "--tools-config: datasets is a list of names, or of {name, tools, alone, profile}"
                .into(),
        );
    };
    let mut out: Vec<ToolsDataset> = Vec::new();
    for d in list {
        let (name, tools, alone, profile) = match d {
            Yaml::String(name) => (name.trim().to_owned(), TOOLS.to_vec(), false, None),
            Yaml::Hash(m) => {
                for k in m.keys() {
                    if !matches!(k.as_str(), Some("name" | "tools" | "alone" | "profile")) {
                        return Err(format!(
                            "--tools-config: a dataset has name, tools, alone and profile, not {}",
                            yaml_text(k)
                        ));
                    }
                }
                let name = d["name"]
                    .as_str()
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_owned();
                let tools = match &d["tools"] {
                    Yaml::BadValue | Yaml::Null => TOOLS.to_vec(),
                    Yaml::Array(names) => {
                        let mut tools = Vec::new();
                        for t in names {
                            let t = t.as_str().unwrap_or_default();
                            let Some(tool) = TOOLS.iter().find(|x| **x == t) else {
                                return Err(format!(
                                    "--tools-config: {name}: tools are among {}, not {t:?}",
                                    TOOLS.join(", ")
                                ));
                            };
                            if !tools.contains(tool) {
                                tools.push(*tool);
                            }
                        }
                        // In the header's order.
                        tools.sort_by_key(|t| TOOLS.iter().position(|x| x == t));
                        tools
                    }
                    _ => return Err(format!("--tools-config: {name}: tools is a list")),
                };
                let alone = match &d["alone"] {
                    Yaml::BadValue | Yaml::Null => false,
                    Yaml::Boolean(b) => *b,
                    _ => {
                        return Err(format!("--tools-config: {name}: alone is true or false"));
                    }
                };
                let profile = match &d["profile"] {
                    Yaml::BadValue | Yaml::Null => None,
                    v => Some(profile_of(&format!("{name}: profile"), v)?),
                };
                (name, tools, alone, profile)
            }
            _ => {
                return Err(
                    "--tools-config: a dataset is a name, or {name, tools, alone, profile}".into(),
                );
            }
        };
        if name.is_empty() {
            return Err("--tools-config: each dataset needs a name".into());
        }
        if tools.is_empty() {
            return Err(format!(
                "--tools-config: {name} has no tools; leave it out of datasets instead"
            ));
        }
        if out.iter().any(|x| x.name == name) {
            return Err(format!("--tools-config: {name} is listed twice"));
        }
        out.push(ToolsDataset {
            name,
            tools,
            alone,
            profile,
        });
    }
    Ok(out)
}

fn basemaps_of(v: &Yaml) -> Result<Vec<Basemap>, String> {
    let Yaml::Array(list) = v else {
        return Err("--tools-config: basemaps is a list of {title, tiles, attribution}".into());
    };
    list.iter()
        .map(|b| {
            if !matches!(b, Yaml::Hash(_)) {
                return Err("--tools-config: each base map is {title, tiles, attribution}".to_owned());
            }
            let field = |k: &str| b[k].as_str().map(str::trim).unwrap_or_default();
            let title = one_line("--tools-config: a base map's title", field("title"), 80)?;
            let tiles = checked_url("--tools-config: a base map's tiles", field("tiles"))?;
            if !(tiles.contains("{z}") && tiles.contains("{x}") && tiles.contains("{y}")) {
                return Err(format!(
                    "--tools-config: base map {title}: tiles is a URL template with {{z}}, {{x}} and {{y}}"
                ));
            }
            let attribution = match field("attribution") {
                "" => String::new(),
                a => one_line("--tools-config: a base map's attribution", a, 200)?,
            };
            let maxzoom = match &b["maxzoom"] {
                Yaml::BadValue | Yaml::Null => Basemap::DEFAULT_MAXZOOM,
                Yaml::Integer(z @ 0..=24) => *z as u8,
                _ => {
                    return Err(format!(
                        "--tools-config: base map {title}: maxzoom is a zoom from 0 to 24"
                    ));
                }
            };
            Ok(Basemap {
                title,
                tiles,
                attribution,
                maxzoom,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_file_over_the_servers_branding() {
        let base = Branding::new(Some("Server"), None, None, None, None).unwrap();
        let c = ToolsConfig::parse(
            "title: Rail\nfooter: © Rail\naccent: '#0b5394'\nlinks:\n  - {label: Privacy, url: https://example.org/p}\n\
             datasets:\n  - name: kg\n    tools: [map, search]\n  - rinf\ndefault: kg\n\
             basemaps:\n  - {title: OSM, tiles: 'https://t.example/{z}/{x}/{y}.png', attribution: © OSM}\n",
            &base,
        )
        .unwrap();
        let b = c.branding.as_ref().unwrap();
        assert_eq!(b.name.as_deref(), Some("Rail"));
        assert_eq!(b.footer.as_deref(), Some("© Rail"));
        assert_eq!(
            b.links,
            [("Privacy".to_owned(), "https://example.org/p".to_owned())]
        );
        assert_eq!(c.tools_of("kg"), ["search", "map"]);
        assert_eq!(c.tools_of("rinf"), TOOLS);
        assert!(c.tools_of("other").is_empty());
        assert!(!c.alone("kg") && !c.alone("rinf"));
        assert!(c.shows("rinf") && !c.shows("other"));
        assert_eq!(c.default.as_deref(), Some("kg"));
        assert_eq!(c.basemaps.as_ref().unwrap()[0].maxzoom, 19);
        // Nothing set: every dataset, every tool, the server's own branding.
        let none = ToolsConfig::parse("", &base).unwrap();
        assert!(none.branding.is_none() && none.shows("x"));
        assert_eq!(none.tools_of("x"), TOOLS);
    }

    #[test]
    fn a_dataset_can_be_an_app_of_its_own() {
        let c = ToolsConfig::parse(
            "datasets:\n  - name: rail\n    alone: true\n  - name: osm\n    alone: false\n    tools: [map]\n  - kg\n",
            &Branding::default(),
        )
        .unwrap();
        assert!(c.alone("rail"));
        assert!(!c.alone("osm") && !c.alone("kg") && !c.alone("other"));
        assert_eq!(c.tools_of("osm"), ["map"]);
        // Without datasets, no dataset is alone.
        assert!(!ToolsConfig::default().alone("rail"));
    }

    #[test]
    fn a_profile_for_the_app_and_per_dataset() {
        let c = ToolsConfig::parse(
            "profile: https://example.org/p/app\ndatasets:\n  - name: kg\n    profile: https://example.org/p/kg\n  - rinf\n",
            &Branding::default(),
        )
        .unwrap();
        // The dataset's own wins over the app's.
        assert_eq!(c.profile_of("kg"), Some("https://example.org/p/kg"));
        assert_eq!(c.profile_of("rinf"), Some("https://example.org/p/app"));
        let per_dataset = ToolsConfig::parse(
            "datasets:\n  - name: kg\n    profile: https://example.org/p/kg\n  - rinf\n",
            &Branding::default(),
        )
        .unwrap();
        assert_eq!(per_dataset.profile_of("rinf"), None);
        // Without datasets, the app's profile for every dataset.
        let app =
            ToolsConfig::parse("profile: https://example.org/p/app", &Branding::default()).unwrap();
        assert_eq!(app.profile_of("any"), Some("https://example.org/p/app"));
        assert_eq!(ToolsConfig::default().profile_of("any"), None);
    }

    #[test]
    fn refuses_html_unknown_keys_and_wrong_values() {
        let base = Branding::default();
        for bad in [
            "colour: red",
            "profile: rail",
            "profile: [https://example.org/p]",
            "datasets: [{name: kg, profile: 'not an iri'}]",
            "logo: javascript:alert(1)",
            "logo: 'https://x.example/\"><script>'",
            "accent: '#ffff00'",
            "links: [{label: x, url: 'ftp://x'}]",
            "datasets: [{name: kg, tools: [admin]}]",
            "datasets: [{name: kg, tools: []}]",
            "datasets: [kg, kg]",
            "datasets: [{name: kg, alone: yes please}]",
            "datasets: [{name: kg, alone: 1}]",
            "datasets: [{name: kg, only: true}]",
            "datasets: [kg]\ndefault: rinf",
            "datasets: [{name: kg, alone: true}, rinf]\ndefault: kg",
            "basemaps: [{title: x, tiles: 'https://t.example/a.png'}]",
            "basemaps: [{title: x, tiles: 'https://t.example/{z}/{x}/{y}', maxzoom: 30}]",
            "title: \"two\\nlines\"",
        ] {
            assert!(ToolsConfig::parse(bad, &base).is_err(), "{bad}");
        }
    }
}
