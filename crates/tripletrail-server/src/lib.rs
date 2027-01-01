//! An HTTP server for tripletrail engines: the
//! [SPARQL 1.1 Protocol](https://www.w3.org/TR/sparql11-protocol/) and the
//! [Graph Store Protocol](https://www.w3.org/TR/sparql11-http-rdf-update/), with Fuseki's
//! URL layout so clients written for Fuseki work unchanged.
//!
//! Every dataset `{ds}` has:
//!
//! - `/{ds}/query` and `/{ds}/sparql` (`GET ?query=`, `POST` form or
//!   `application/sparql-query`): queries only,
//! - `/{ds}/update` (`POST` form or `application/sparql-update`),
//! - `/{ds}`: queries and updates,
//! - `/{ds}/data` (`GET`/`HEAD`/`PUT`/`POST`/`DELETE`, `?graph=<iri>` or `?default`; without
//!   either, the whole dataset), and `/{ds}/get` (read only),
//! - `/{ds}/explain`: evaluates a query and returns its plan with row counts and timings,
//! - `/{ds}/describe?iri=<iri>`: the description of a resource, with content negotiation.
//!
//! With [`Options::base_iris`], the datasets' own IRIs dereference too (Linked Data, see
//! `linked_data.rs`).
//!
//! With one dataset, the same paths without `/{ds}` work too. `/$/ping` and `/$/datasets` are
//! for health checks, and `/$/status` says whether each dataset's spatial index is built
//! (`"ready": true` once all are), for clients that want to wait for it.

// No `unwrap`, `expect` or `panic!` outside tests (#400): a request or a load answers with an
// error instead. Where one truly cannot fail, a local `#[allow]` says why. Tests may use them
// (clippy.toml).
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod access;
mod access_change;
mod access_history;
mod access_review;
mod admin;
mod api_security;
pub mod auto_compact;
mod json_number;
mod kept;
#[doc(hidden)]
pub use admin::store_info_json;
mod archive;
mod area;
#[cfg(feature = "enterprise")]
mod audit;
pub mod auth;
pub mod binary_rdf;
pub mod branding;
mod browser;
mod class_crs;
mod class_names;
pub mod config;
mod crew;
#[cfg(feature = "postgres")]
pub mod database_sources;
mod dcat;
mod decimal_comma;
mod describe_view;
pub mod docs_site;
pub mod examples;
mod facet_index;
mod facet_reach;
#[cfg(feature = "replication")]
pub mod failover;
pub mod fuseki_config;
mod geometry_ways;
mod id_results;
mod import;
mod import_again;
mod import_coordinates;
mod import_draft;
#[doc(hidden)]
pub mod jena_binary;
#[doc(hidden)]
pub mod jena_rules;
mod json_results;
pub mod lift;
mod lift_out;
mod limits;
mod linked_data;
mod lon_lat;
mod map_state;
mod mcp;
mod memory;
mod metrics;
mod native_terms;
mod near;
mod numbers;
mod ogc;
mod on_violation;
#[cfg(feature = "otel")]
pub mod otel;
#[cfg(any(
    feature = "git",
    feature = "otel",
    feature = "replication",
    feature = "enterprise"
))]
pub mod outbound;
pub mod password;
pub mod pipeline;
pub mod pipeline_export;
mod policy;
mod policy_edit;
mod profile;
mod rdf4j;
mod rdf_body;
#[doc(hidden)]
pub mod rdf_formats;
mod rdf_patch;
mod reader_caches;
mod reason;
#[cfg(feature = "replication")]
mod replication;
mod rest;
pub mod rete;
pub mod routes;
mod row_form;
mod row_policies;
pub mod schema_lift;
pub mod schema_tools;
mod service_description;
mod shape_copies;
mod shapes;
#[cfg(feature = "git")]
mod shapes_git;
#[cfg(all(feature = "enterprise", feature = "git"))]
mod shapes_review;
mod similar;
mod slow_log;
#[cfg(feature = "enterprise")]
mod sso;
mod stop;
pub mod testing;
mod text_results;
mod threads;
mod tiles;
#[cfg(feature = "tls")]
mod tls;
pub mod tools_config;
mod ui;
mod validators;
mod void;
mod workspace;
mod workspace_history;
mod workspace_pipeline;

use admin::{Entry, Operation, Registry, Tasks};
pub use admin::{Mode, open_dataset};
#[cfg(feature = "replication")]
pub use replication::{Follow, follow, promoted_replicas, rejoined_replicas, serve_promoted};
pub use shapes::{folder_files, pack_check};
use tripletrail::geo::sync::LockUnpoisoned;
use tripletrail::geo::sync::RwLockUnpoisoned;
use tripletrail::oxigraph::io::{RdfFormat, RdfParser};
use tripletrail::oxigraph::model::{GraphName, GraphNameRef, NamedNode, NamedOrBlankNode};
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::oxigraph::sparql::results::{QueryResultsFormat, QueryResultsSerializer};
use tripletrail::spatial::IndexedPredicates;
use tripletrail::{Engine, ReadableGraphs};

/// Checks the name of a dataset or alias (#1333), whichever way it comes: the admin API,
/// `serve`'s `--dataset`, `--attach`, `--alias` and `--pack`, or its configuration file. A
/// name is up to 200 letters, digits, `_`, `-` and `.`, not starting with `.`: one path segment
/// that no reserved path (`/$/`, `/~/`) takes, so that the dataset can be reached.
pub fn check_dataset_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "invalid dataset name {name:?}: use up to 200 letters, digits, '_', '-' and '.', \
             not starting with '.'"
        ))
    }
}

/// Checks a `--catalog` file (see [`Options::catalog`]): an error says where its Turtle is
/// wrong.
pub fn check_catalog(text: &str) -> Result<(), String> {
    dcat::parse(text, "http://localhost/").map(|_| ())
}
use crew::Crew;
use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use threads::{Deadline, run_deep, spawn_deep};
use tiny_http::{Header, Method, Request, Response, StatusCode};
pub use ui::{TOOLS_API, write_tools_bundle};
pub use workspace::WorkspaceOptions;

/// Where an inferred triple came from, as JSON in the one format of the workbench's "why?"
/// panel (#401): `{"kind": "rule", "rule", "shape", "focus", "group", "pass", "bindings"}`.
pub fn provenance_json(origin: &tripletrail::shacl::Origin) -> serde_json::Value {
    reason::origin(origin)
}

/// A base map the Map page offers besides the server's own (`--map-basemap`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Basemap {
    /// The title in the Map page's menu.
    pub title: String,
    /// An XYZ raster tile URL template.
    pub tiles: String,
    /// Its credit (HTML).
    pub attribution: String,
    /// The last zoom the provider has tiles for: the map shows those tiles enlarged beyond it.
    pub maxzoom: u8,
}

impl Basemap {
    /// The zoom a base map's tiles go up to when nothing says otherwise.
    pub const DEFAULT_MAXZOOM: u8 = 19;
}

/// Said at start, daily and in `/$/license` while an audit log runs without a licence that
/// covers it (enterprise #228).
#[cfg(feature = "enterprise")]
pub const AUDIT_UNLICENSED: &str = "the audit log keeps running, but the TripleTrail Enterprise \
     licence does not cover audit: a new audit log (a fresh file, or one rotated by hand) will \
     not start until a licence that covers audit is installed";

/// How long a connection may stay idle before the server closes it, unless the options say
/// otherwise (`--keep-alive-timeout`).
pub const DEFAULT_KEEP_ALIVE_TIMEOUT: Duration = Duration::from_secs(60);

/// A running server's settings.
#[derive(Clone, Debug)]
pub struct Options {
    /// For tests only: routes let a caller with limited write grants through without their
    /// own checks, so that the store's check at commit (DR 0020) is what refuses.
    #[doc(hidden)]
    pub unchecked_route_writes: bool,
    /// Longest a query or update may run; `None` for no limit. A request may ask for less
    /// with a `timeout` parameter in seconds, never for more.
    pub timeout: Option<Duration>,
    /// Worker threads answering requests.
    pub threads: usize,
    /// How long a connection may send nothing, between requests or within one, or take nothing
    /// of its answer, before it is closed (#1037); a body has to bring at least 240 bytes a
    /// second over it. `None` keeps it open until the client closes it. Each open connection
    /// holds a thread.
    pub keep_alive_timeout: Option<Duration>,
    /// Adds `Access-Control-Allow-Origin: *` and answers CORS preflight requests.
    pub cors: bool,
    /// Without [`Options::cors`]: the origins (`https://example.com`) whose cross-origin
    /// requests are allowed; others get no CORS headers.
    pub cors_origins: Vec<String>,
    /// The host names this server answers to when it has no authentication (`--allowed-host`):
    /// `kg.example.org`, `.example.org` for it and the names under it, or `*` for any. IP
    /// addresses and `localhost` are always answered. Empty: any name when listening beyond
    /// loopback, none when listening on loopback (against DNS rebinding).
    pub allowed_hosts: Vec<String>,
    /// When set, writes (updates, and `POST`/`PUT`/`DELETE` on `/{ds}/data`) need
    /// `Authorization: Bearer <token>` (this token or the admin token). Queries stay open.
    pub update_token: Option<String>,
    /// Largest query, update or form body accepted, in bytes; `None` for no limit. Larger
    /// bodies are answered with 413.
    pub max_body: Option<usize>,
    /// Run the optional schema tools (`xsd2rdf`, `jsonschema2rdf`, `openapi2rdf`, `asn2rdf`
    /// found on the `PATH`) on an uploaded schema, `POST /{ds}/import/{id}/schema` (#276).
    /// Off by default: they are programs outside the server.
    pub schema_tools: bool,
    /// Largest Graph Store upload (`PUT`/`POST` on `/data`) accepted, in bytes; `None` for
    /// no limit. An upload is held in memory while it is checked, so this bounds that too.
    pub max_upload: Option<usize>,
    /// Most bytes one pull from a git repository (shapes, #137, or a workspace, #400) may
    /// add to its copy on disk, and may read from the commit (#419); `None` for no limit.
    pub git_fetch: Option<u64>,
    /// When set, admin requests that change something (`POST`, `PUT`, `DELETE` under `/$/`)
    /// need `Authorization: Bearer <token>`.
    pub admin_token: Option<String>,
    /// Where datasets created over the admin API with `type=disk` go (`<location>/<name>`).
    pub location: Option<PathBuf>,
    /// The configuration file the server was started with (`serve --config`), for `/$/server`.
    pub config_file: Option<PathBuf>,
    /// Where `POST /$/backup/{name}` writes, and `from=` restores from.
    pub backup_dir: Option<PathBuf>,
    /// The backups of each dataset kept in `backup_dir`: after a backup succeeds, older ones
    /// of the same dataset beyond this many are deleted. `None` keeps them all.
    pub backup_keep: Option<usize>,
    /// Where the write-ahead logs of on-disk datasets are archived when a checkpoint retires
    /// them, in a directory per dataset: with store backups, they restore a dataset to any
    /// point in time (#222).
    pub wal_archive: Option<PathBuf>,
    /// How many retired write-ahead logs each on-disk dataset keeps in its directory, for
    /// read replicas to read to their end (#217); with fewer, a replica that falls behind
    /// a checkpoint copies the whole dataset again.
    pub keep_logs: u64,
    /// How many vectors of one length `tt:nearest` compares one by one before it builds a
    /// graph of them and searches that, approximately (#236); 0 keeps every search exact.
    pub vector_graph_min: usize,
    /// `geof:` tests and distances between geometries in different CRSs are an error on
    /// every dataset (`--strict-crs`, [`tripletrail::Engine::with_strict_crs`]).
    pub strict_crs: bool,
    /// How many read replicas must hold a write before it answers (#217): 0 (the default)
    /// answers once the write is on the leader's disk.
    pub sync_replicas: usize,
    /// How long a write waits for `sync_replicas` replicas; it then answers anyway, with
    /// `TripleTrail-Replicas` saying how many hold it.
    pub sync_timeout: std::time::Duration,
    /// User-defined functions (`--functions`) every dataset's queries can call (#235).
    pub functions: tripletrail::udf::Functions,
    /// The predicates whose geometries datasets attached at runtime index.
    pub indexed: IndexedPredicates,
    /// `--text-properties` (#188): the properties full-text search indexes in a dataset
    /// besides the ones it always indexes, by dataset name (`*` for every dataset). Given to
    /// every dataset when it is served, those created or attached at run time too.
    pub text_properties: Vec<(String, tripletrail::oxigraph::model::NamedNode)>,
    /// `--time-offset` (#300): the offset, in minutes, the temporal functions read values
    /// without a timezone at, by dataset name (`*` for every dataset); UTC without one.
    pub time_offsets: Vec<(String, i64)>,
    /// Serve the admin web UI at `/$/ui/` (and redirect `/` to it).
    pub ui: bool,
    /// `--docs-dir` (#2064): the folder of the documentation site, as [`docs_site::folder`] gives
    /// it, to serve at `/$/docs/`.
    pub docs_dir: Option<std::path::PathBuf>,
    /// Serve the tools app at `/~/` (#1334): search, map, explore, describe and query, for
    /// readers. Without the admin UI, `/` redirects to it.
    pub tools: bool,
    /// Serve a Model Context Protocol endpoint at `/{ds}/mcp` (#153), for AI agents.
    pub mcp: bool,
    /// Load MatGUI from this URL prefix (e.g. a CDN) instead of the copy built into the
    /// binary; the prefix must hold `yasgui.min.js` and `yasgui.min.css`.
    pub matgui_url: Option<String>,
    /// Origins of other sites that may frame the tools app and the describe pages (#47,
    /// `frame-ancestors`), each checked by [`frame_ancestor`]; empty for this server only.
    pub frame_ancestors: Vec<String>,
    /// The XYZ raster tile URL template under the describe pages' interactive map, and its
    /// attribution; without it the map has no base map and fetches nothing from elsewhere.
    pub map_tiles: Option<String>,
    pub map_attribution: Option<String>,
    /// More base maps the Map page offers besides `map_tiles` (`--map-basemap`).
    pub map_basemaps: Vec<Basemap>,
    /// The tools app's title, footer, datasets, tools and base maps (`--tools-config`, #45).
    pub tools_config: tools_config::ToolsConfig,
    /// The name, favicon, logo and colour of the pages (`--site-*`, #262).
    pub branding: branding::Branding,
    /// The Query page's example queries and default query text (`--examples`,
    /// `--default-query`, #262), at `/{ds}/examples`.
    pub examples: examples::Examples,
    /// Write one JSON line per request to standard output.
    pub log_requests: bool,
    /// `--hide-version`: the `Server` header says `TripleTrail`, without the version, and so do
    /// the answers to callers without credentials.
    pub hide_version: bool,
    /// `--base-path` (#588): the path a reverse proxy serves the server under, such as `/tt`,
    /// without a trailing slash; empty at the root. The proxy takes it off before passing a
    /// request on. The server puts it in front of the root paths it writes: links and scripts
    /// in its HTML pages, `Location` headers, and the URLs in its API answers.
    pub base_path: String,
    /// On SIGTERM or Ctrl-C, how long running requests may take before the server exits
    /// (see [`Server::run_until_signal`]).
    pub shutdown_grace: Duration,
    /// Longest a request of the map (`/{ds}/tiles/…`) or the OGC API (`/{ds}/ogc/…`) may run,
    /// all its queries together (#878); `None` for no limit. Such a request also stops when
    /// its client closes the connection.
    pub map_timeout: Option<Duration>,
    /// How long browsers and shared caches may keep a map tile whose URL names the current
    /// tile version (#869, DR 0014), in seconds; 0 for `no-cache` on every tile.
    pub tile_max_age: u64,
    /// Compacting the dictionaries of datasets on disk by themselves (#760).
    pub auto_compact: auto_compact::Options,
    /// Linked Data: `(prefix, dataset)` pairs. A request whose URL starts with `prefix` and
    /// is none of the server's own paths is answered with the description of the resource
    /// with that IRI, from `dataset`.
    pub base_iris: Vec<(String, String)>,
    /// The DCAT-AP catalog at `/.well-known/dcat`: a Turtle file with what the server
    /// cannot know (titles, publisher, licence, ...), its relative IRIs resolved against the
    /// server's URL (`<#catalog>`, `<{dataset}/void#dataset>`). See [`dcat`].
    pub catalog: Option<String>,
    /// Linked Data: answer a request for a resource itself with `303 See Other` to its
    /// document (`{iri}.ttl`, ...) instead of with the document.
    pub see_other: bool,
    /// Write a JSON line with the full text of each query or update that takes at least this
    /// long (body included) to standard error. Off when `None`: query text can hold data.
    pub slow_query: Option<Duration>,
    /// With `slow_query`: also write the text of each query a slow map, OGC, REST or GraphQL
    /// request ran inside, not only its hash (#885).
    pub slow_query_texts: bool,
    /// OpenTelemetry traces (#220): sent when an endpoint is set.
    #[cfg(feature = "otel")]
    pub otlp: otel::OtlpOptions,
    /// Most rows (solutions, or triples of a CONSTRUCT / DESCRIBE) one query may answer;
    /// `None` for no limit. A request may ask for less with `max-rows`, never for more. A
    /// larger result is refused with 413, or cut with `partial=true`.
    pub max_rows: Option<usize>,
    /// Who may call (#199): a sparql-guard configuration (or its `auth` object) with API
    /// keys, trusted proxy headers and anonymous access, reloaded when the file changes.
    /// When set, every request but `/$/ping` and `/$/ready` needs an identity; writes need
    /// the group `tripletrail:writer` or `tripletrail:admin`, admin changes `tripletrail:admin`.
    /// [`Options::update_token`] and [`Options::admin_token`] become keys of those groups.
    pub auth_config: Option<PathBuf>,
    /// Per-dataset limits (#225): a JSON file with `default` and per-dataset `datasets`
    /// entries of `maxConcurrent`, `maxQueued`, `queueTimeout`, `timeout`, `maxTimeout`,
    /// `maxRows` and `maxUpload`, read again when it changes. What it leaves out comes from
    /// the options above.
    pub limits: Option<PathBuf>,
    /// Serve HTTPS with this certificate chain and private key (PEM), read again when the
    /// files change or on SIGHUP. Both or neither.
    pub tls_cert: Option<PathBuf>,
    pub tls_key: Option<PathBuf>,
    /// `SERVICE <https://…>` to remote SPARQL endpoints (#192): the endpoints allowed (IRI
    /// prefixes; none by default, so remote calls fail), the time and size limits of a call,
    /// and how long answers are reused.
    #[cfg(feature = "remote-service")]
    pub remote_services: tripletrail::remote::RemoteConfig,
    /// How many of those calls run at once, over all datasets: a quarter of `threads` by
    /// default, and at least one. It sets `remote_services.calls`.
    #[cfg(feature = "remote-service")]
    pub service_max_calls: Option<usize>,
    /// PostgreSQL tables queries may read live through Facade-X
    /// (`SERVICE <x-sparql-anything:table=…,database=<name>>`, #216): none by default.
    #[cfg(feature = "postgres")]
    pub database_sources: database_sources::DatabaseSources,
    /// The workbench's workspaces (#400) under `/$/workspaces`: where they are kept, how long
    /// a scratch workspace lives, and their caps.
    pub workspaces: WorkspaceOptions,
    /// The TripleTrail Enterprise licence, as checked at start (#734). Its standing is worked
    /// out again on each use, as days pass.
    #[cfg(feature = "enterprise")]
    pub license: Result<
        tripletrail_enterprise::license::License,
        tripletrail_enterprise::license::LicenseError,
    >,
    /// The audit log (#207, TripleTrail Enterprise): a JSON line for each change and admin call,
    /// hash-chained.
    #[cfg(feature = "enterprise")]
    pub audit_log: Option<PathBuf>,
    /// The audit log also has a line for each query and other read of a dataset.
    #[cfg(feature = "enterprise")]
    pub audit_reads: bool,
    /// Where audit lines also go: `udp://HOST:PORT` or `tcp://HOST:PORT`, a syslog collector.
    #[cfg(feature = "enterprise")]
    pub audit_syslog: Option<String>,
    /// Changes are refused while the audit log cannot be written.
    #[cfg(feature = "enterprise")]
    pub audit_required: bool,
}

/// The edition of this build: `open` (Apache-2.0) or `enterprise` (#734).
pub const EDITION: &str = {
    #[cfg(feature = "enterprise")]
    {
        tripletrail_enterprise::EDITION
    }
    #[cfg(not(feature = "enterprise"))]
    {
        "open"
    }
};

impl Options {
    /// The enterprise licence's standing today.
    #[cfg(feature = "enterprise")]
    pub fn license_status(&self) -> tripletrail_enterprise::license::Status {
        tripletrail_enterprise::license::Status::of(
            &self.license,
            tripletrail_enterprise::license::Date::today(),
        )
    }
}

impl Options {
    /// The branding of the tools app: `--tools-config`'s over the server's (#45).
    pub(crate) fn tools_brand(&self) -> &branding::Branding {
        self.tools_config
            .branding
            .as_ref()
            .unwrap_or(&self.branding)
    }

    /// The `--text-properties` of the dataset `name`: its own and those given for `*`.
    pub fn text_properties_of(&self, name: &str) -> Vec<tripletrail::oxigraph::model::NamedNode> {
        let mut out: Vec<tripletrail::oxigraph::model::NamedNode> = Vec::new();
        for (n, p) in &self.text_properties {
            if (n == "*" || n == name) && !out.contains(p) {
                out.push(p.clone());
            }
        }
        out
    }

    /// The `--time-offset` of the dataset `name`: its own, else the one for `*`, else 0.
    pub fn time_offset_of(&self, name: &str) -> i64 {
        let of = |n: &str| self.time_offsets.iter().rev().find(|(d, _)| d == n);
        of(name).or_else(|| of("*")).map_or(0, |(_, m)| *m)
    }
}

impl Default for Options {
    fn default() -> Self {
        Self {
            unchecked_route_writes: false,
            timeout: None,
            threads: 4,
            config_file: None,
            cors: false,
            cors_origins: Vec::new(),
            allowed_hosts: Vec::new(),
            update_token: None,
            max_body: Some(16 << 20),
            schema_tools: false,
            max_upload: None,
            git_fetch: Some(256 << 20),
            admin_token: None,
            location: None,
            backup_dir: None,
            backup_keep: None,
            wal_archive: None,
            keep_logs: 1,
            vector_graph_min: tripletrail::vector::GRAPH_MIN,
            strict_crs: false,
            sync_replicas: 0,
            sync_timeout: std::time::Duration::from_secs(10),
            keep_alive_timeout: Some(DEFAULT_KEEP_ALIVE_TIMEOUT),
            functions: Default::default(),
            indexed: IndexedPredicates::default(),
            text_properties: Vec::new(),
            time_offsets: Vec::new(),
            ui: true,
            docs_dir: None,
            tools: false,
            mcp: false,
            matgui_url: None,
            frame_ancestors: Vec::new(),
            map_tiles: None,
            map_attribution: None,
            map_basemaps: Vec::new(),
            tools_config: tools_config::ToolsConfig::default(),
            branding: branding::Branding::default(),
            examples: examples::Examples::default(),
            log_requests: false,
            hide_version: false,
            base_path: String::new(),
            shutdown_grace: Duration::from_secs(30),
            map_timeout: Some(DEFAULT_MAP_TIMEOUT),
            tile_max_age: DEFAULT_TILE_MAX_AGE,
            auto_compact: auto_compact::Options::default(),
            base_iris: Vec::new(),
            see_other: false,
            catalog: None,
            slow_query: None,
            slow_query_texts: false,
            #[cfg(feature = "otel")]
            otlp: otel::OtlpOptions::default(),
            max_rows: None,
            auth_config: None,
            limits: None,
            tls_cert: None,
            tls_key: None,
            #[cfg(feature = "remote-service")]
            remote_services: Default::default(),
            #[cfg(feature = "remote-service")]
            service_max_calls: None,
            #[cfg(feature = "postgres")]
            database_sources: Default::default(),
            workspaces: WorkspaceOptions::default(),
            #[cfg(feature = "enterprise")]
            license: Err(tripletrail_enterprise::license::LicenseError::Missing),
            #[cfg(feature = "enterprise")]
            audit_log: None,
            #[cfg(feature = "enterprise")]
            audit_reads: false,
            #[cfg(feature = "enterprise")]
            audit_syslog: None,
            #[cfg(feature = "enterprise")]
            audit_required: false,
        }
    }
}

/// The changes a server without credentials lets anyone make (#401): see
/// [`Server::open_for_changes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenFor {
    /// Writes (updates and uploads): no `--update-token`.
    Writes,
    /// Admin changes (datasets, backups, limits): no `--admin-token`.
    Admin,
    /// Both.
    Both,
}

impl OpenFor {
    /// Open for changes without `--auth-config` (which identifies every caller), with the
    /// update token (`update`) or the admin token (`admin`) missing.
    pub fn of(auth: bool, update: bool, admin: bool) -> Option<Self> {
        match (auth, update, admin) {
            (true, _, _) | (false, true, true) => None,
            (false, false, true) => Some(Self::Writes),
            (false, true, false) => Some(Self::Admin),
            (false, false, false) => Some(Self::Both),
        }
    }

    /// What is open, as messages say it.
    pub fn describe(self) -> &'static str {
        match self {
            Self::Writes => "writes (no --update-token)",
            Self::Admin => "admin changes (no --admin-token)",
            Self::Both => "writes and admin changes (no --update-token and no --admin-token)",
        }
    }
}

/// An HTTP server over named engines.
pub struct Server {
    http: Arc<tiny_http::Server>,
    /// The public address, when it is not the HTTP server's (with TLS).
    public: Option<SocketAddr>,
    state: Arc<State>,
    threads: usize,
}

pub(crate) struct State {
    /// The audit log (#207), when one is kept.
    #[cfg(feature = "enterprise")]
    pub(crate) audit: Option<tripletrail_enterprise::audit::Log>,
    /// Where finished spans go (#220), when traces are on.
    #[cfg(feature = "otel")]
    pub(crate) tracer: Option<Arc<otel::Tracer>>,
    pub(crate) registry: RwLock<Registry>,
    pub(crate) options: Options,
    pub(crate) tasks: Tasks,
    /// The one online compaction of the server at a time (#760).
    pub(crate) compaction: auto_compact::Running,
    /// Datasets are still being opened (see [`Handle::set_starting`]).
    pub(crate) starting: AtomicBool,
    /// A shutdown has begun: no new requests are taken.
    pub(crate) stopping: AtomicBool,
    /// A shutdown was asked for, by a signal or [`Handle::stop`].
    stop_requested: AtomicBool,
    /// Requests being answered, their bodies included.
    pub(crate) in_flight: AtomicUsize,
    pub(crate) started: SystemTime,
    pub(crate) auth: Option<auth::Auth>,
    /// The server listens on a loopback address only.
    pub(crate) loopback: bool,
    pub(crate) limits: Option<limits::LimitsFile>,
    #[cfg(feature = "tls")]
    pub(crate) tls: Option<Arc<tls::Tls>>,
    pub(crate) callers: Arc<limits::CallerGate>,
    pub(crate) rdf4j: rdf4j::Rdf4j,
    pub(crate) workspaces: workspace::Workspaces,
    /// Facade-X with the database sources, shared by every dataset (one connection each).
    #[cfg(feature = "postgres")]
    pub(crate) fx: Option<tripletrail::fx::FxConfig>,
    /// The datasets this server follows from a leader, and how they are doing (#217).
    #[cfg(feature = "replication")]
    pub(crate) replicas:
        std::sync::Mutex<std::collections::BTreeMap<String, Arc<replication::Status>>>,
    /// Requests waiting for a `TripleTrail-Min-Version` on any replica, each holding a worker.
    #[cfg(feature = "replication")]
    pub(crate) replica_waits: AtomicUsize,
    /// Where the followers of this server's datasets stand (#217).
    #[cfg(feature = "replication")]
    pub(crate) acks: replication::Acks,
    /// Writes waiting for --sync-replicas on threads of their own.
    #[cfg(feature = "replication")]
    pub(crate) sync_waiters: AtomicUsize,
    /// The leases this server holds, by dataset (#778): a dataset with one takes writes only
    /// before its deadline (see [`failover`]).
    #[cfg(feature = "replication")]
    pub(crate) leases: std::sync::Mutex<std::collections::BTreeMap<String, Arc<failover::Lease>>>,
    /// The datasets that are to take part in a failover cluster, not yet watched
    /// ([`Handle::join_failover_later`], #781): they take no writes meanwhile.
    #[cfg(feature = "replication")]
    pub(crate) failover_pending: std::sync::Mutex<std::collections::BTreeSet<String>>,
    /// The datasets this server takes part in a failover cluster of (`--failover`, #779).
    #[cfg(feature = "replication")]
    pub(crate) failover:
        std::sync::Mutex<std::collections::BTreeMap<String, Arc<failover::election::Member>>>,
    /// The rest of the large answers of MCP tools, for `result_rows` (#495).
    pub(crate) mcp_pages: mcp::Pages,
    /// The datasets that `<location>/.datasets.json` keeps (#1570): those made or attached
    /// through the admin API. Held while the file is written.
    pub(crate) kept: std::sync::Mutex<kept::Book>,
}

impl State {
    /// `engine` with the server's settings that belong to the engine: the remote SERVICE
    /// endpoints it may call.
    pub(crate) fn prepare(&self, name: &str, engine: Engine) -> Engine {
        engine.set_text_properties(&self.options.text_properties_of(name));
        engine.set_vector_graph_min(self.options.vector_graph_min);
        // Most workers stay free for other requests while the full-text index is built.
        engine.set_text_waiting((self.options.threads / 4).max(1));
        engine.set_time_offset(self.options.time_offset_of(name));
        if let tripletrail::store::Dataset::TripleTrail(store) = engine.store() {
            store.set_log_retention(self.options.keep_logs);
        }
        if let Some(archive) = &self.options.wal_archive
            && let tripletrail::store::Dataset::TripleTrail(store) = engine.store()
            && store.is_persistent()
            && let Err(e) = store.set_wal_archive(Some(archive.join(name)))
        {
            eprintln!("archiving the write-ahead log of {name}: {e}");
        }
        let engine = engine.with_strict_crs(self.options.strict_crs);
        let engine = if self.options.functions.is_empty() {
            engine
        } else {
            engine.with_functions(self.options.functions.clone())
        };
        #[cfg(feature = "postgres")]
        let engine = match &self.fx {
            Some(config) => engine
                .with_fx(config.clone())
                .with_fx_graphs(self.options.database_sources.graphs.clone()),
            None => engine,
        };
        #[cfg(feature = "remote-service")]
        if !self.options.remote_services.allow.is_empty() {
            return engine.with_remote_services(self.options.remote_services.clone());
        }
        engine
    }
}

/// How often `serve` checks whether a dataset's map should be made again after a write
/// ([`Handle::rewarm_map`]).
pub const MAP_WATCH: Duration = Duration::from_secs(30);

/// What [`Handle::rewarm_map`] remembers of a dataset between calls.
#[derive(Clone, Copy, Debug, Default)]
pub struct MapWatch {
    made: Option<ogc::DataVersion>,
    seen: Option<ogc::DataVersion>,
}

/// Adds datasets to a running server and reports its start-up, for a server that opens its
/// datasets after it starts listening (so health checks answer meanwhile).
#[derive(Clone)]
pub struct Handle {
    state: Arc<State>,
}

impl Handle {
    /// Installs the shape pack in the folder `dir` on the dataset `name` (#148, `serve
    /// --pack`), unless that release is installed already: see [`shapes::install_folder`].
    /// Answers what was done.
    pub fn install_pack(&self, name: &str, dir: &Path) -> Result<String, String> {
        let entry = self
            .state
            .registry
            .read_unpoisoned()
            .datasets
            .get(name)
            .cloned()
            .ok_or_else(|| format!("no dataset {name}"))?;
        shapes::install_folder(&self.state, &entry, dir)
    }

    /// Builds the string ranks of the dataset `name` (the order of its IRIs and strings, which
    /// `MIN`, `MAX` and `ORDER BY` read) ahead of the first query that needs them (`serve`,
    /// unless `--no-warm-up`), for a dictionary of at most 16 million terms (128 MB). Answers
    /// what was done, `None` when nothing was.
    pub fn warm_ranks(&self, name: &str) -> Option<String> {
        const MAX_TERMS: usize = 1 << 24;
        let entry = self
            .state
            .registry
            .read_unpoisoned()
            .datasets
            .get(name)
            .cloned()?;
        let tripletrail::store::Dataset::TripleTrail(store) = entry.engine.store() else {
            return None;
        };
        let started = std::time::Instant::now();
        let terms = store.snapshot().warm_string_ranks(MAX_TERMS)?;
        Some(format!(
            "string ranks of {terms} terms in {:.2} s",
            started.elapsed().as_secs_f64()
        ))
    }

    /// Builds the value-ordered columns that range FILTERs on numbers and dates read, for the
    /// dataset `name`'s predicates of such values with at most a million distinct ones, ahead
    /// of the first query that needs them (#1327; `serve`, unless `--no-warm-up`), within half
    /// of the facet indexes' budget: an eighth of the dataset's `maxMemory` or of
    /// `--memory-limit`, the lower, or with neither of the machine's memory (#1331). Answers
    /// what was done, `None` when nothing was.
    pub fn warm_ranges(&self, name: &str) -> Option<String> {
        const MAX_VALUES: usize = 1_000_000;
        let entry = self
            .state
            .registry
            .read_unpoisoned()
            .datasets
            .get(name)
            .cloned()?;
        let started = std::time::Instant::now();
        let max_bytes = facet_index::budget(limits::Limits::of(&self.state, name).max_memory)
            .map_or(usize::MAX, |b| b / 2);
        let done = entry.engine.warm_range_columns(MAX_VALUES, max_bytes)?;
        let mut line = format!(
            "range indexes: {} built in {:.2} s",
            done.built,
            started.elapsed().as_secs_f64()
        );
        if done.left_out > 0 {
            line += &format!(
                ", {} left to the first query that needs them (past {} of memory)",
                done.left_out,
                if max_bytes < 1_000_000 {
                    format!("{} kB", max_bytes / 1000)
                } else {
                    format!("{} MB", max_bytes / 1_000_000)
                }
            );
        }
        Some(line)
    }

    /// Makes the map of the dataset `name` ahead of its first visitor (#92, `serve`, unless
    /// `--no-warm-up`): its collections and their unfiltered facet counts, kept in the caches
    /// requests read, each facet query under the dataset's timeout and the whole in at most
    /// five minutes. Answers what was done.
    pub fn warm_map(&self, name: &str) -> Result<String, String> {
        self.warm_map_within(name, tiles::WARM_UP_LIMIT)
    }

    /// [`Handle::warm_map`] in at most `within`.
    pub fn warm_map_within(&self, name: &str, within: Duration) -> Result<String, String> {
        let entry = self
            .state
            .registry
            .read_unpoisoned()
            .datasets
            .get(name)
            .cloned()
            .ok_or_else(|| format!("no dataset {name}"))?;
        let started = std::time::Instant::now();
        let warmed = tiles::warm(&self.state, &entry, within).map_err(|e| e.1)?;
        let mut done = format!(
            "map ready: {} in {:.1} s",
            if warmed.collections == 1 {
                "1 collection and its facets".to_owned()
            } else {
                format!("{} collections and their facets", warmed.collections)
            },
            started.elapsed().as_secs_f64()
        );
        if !warmed.left.is_empty() {
            done = format!(
                "map made ahead in part: the facets of {} of {} collections in {:.1} s; \
                 out of time ({} s) for {}, which the first request makes",
                warmed.counted,
                warmed.collections,
                started.elapsed().as_secs_f64(),
                within.as_secs(),
                warmed.left.join(", ")
            );
        }
        if warmed.graphs == warmed.of_graphs && warmed.graphs > 0 {
            done.push_str(&format!(
                ", and in each of its {} named graphs",
                warmed.graphs
            ));
        } else if warmed.of_graphs > 0 {
            done.push_str(&format!(
                ", and in {} of its {} named graphs (out of time for the others)",
                warmed.graphs, warmed.of_graphs
            ));
        }
        if warmed.updated > 0 {
            done.push_str(&format!(
                ", with the facet values of {} brought up to date from the writes since",
                if warmed.updated == 1 {
                    "1 collection".to_owned()
                } else {
                    format!("{} collections", warmed.updated)
                }
            ));
        }
        if warmed.carried > 0 {
            done.push_str(&format!(
                ", keeping {} map tiles away from what the writes changed",
                warmed.carried
            ));
        }
        if !warmed.failed.is_empty() {
            done.push_str(&format!(
                "; facets that failed: {}",
                warmed.failed.join("; ")
            ));
        }
        if !warmed.boxless.is_empty() {
            // Named, as their box filters and tiles take a query each (#887).
            done.push_str(&format!(
                "; no boxes in the facet index of {} (geometries not all in CRS84): its box \
                 filters and tiles are read with a query each",
                warmed.boxless.join(", ")
            ));
        }
        if !warmed.unindexed.is_empty() {
            // Made after it, one at a time, rather than read with a query per tile (#643).
            done.push_str(&format!(
                "; out of time for the facet index of {}, which is made in the background",
                warmed.unindexed.join(", ")
            ));
            tiles::index_later_all(&self.state, &entry, &warmed.unindexed);
        }
        Ok(done)
    }

    /// Makes the map of the dataset `name` again ([`Handle::warm_map`]) once a write or a
    /// change of its shapes has left the made one out of date and the dataset has kept still
    /// since the call before (#258): a load of many batches is warmed once, after its last
    /// batch. `serve` calls it every [`MAP_WATCH`] for each dataset, unless `--no-warm-up`,
    /// so that the first visitor after a load does not wait for the facet counts. `warmed`
    /// holds what the last warm-up saw: the data version it was made for and the version seen
    /// at the call before, which this updates. Answers `None` when there was nothing to do.
    pub fn rewarm_map(&self, name: &str, warmed: &mut MapWatch) -> Option<Result<String, String>> {
        let entry = self
            .state
            .registry
            .read_unpoisoned()
            .datasets
            .get(name)
            .cloned()?;
        let now = ogc::data_version(&self.state, &entry)?;
        let seen = warmed.seen.replace(now);
        if warmed.made == Some(now) || seen != Some(now) {
            return None;
        }
        // One warm-up of a dataset at a time (#476): while a request's background warm-up
        // runs, this one waits for a later call, which finds the counts made already.
        let _slot = tiles::warm_slot(&entry)?;
        // The version is read before the warm-up: a write during it is warmed at a later call.
        warmed.made = Some(now);
        self.warm_ranks(name);
        Some(self.warm_map(name))
    }

    /// The data version of the dataset `name` now, which [`Handle::rewarm_map`] compares.
    pub fn map_watch(&self, name: &str) -> MapWatch {
        let version = self
            .state
            .registry
            .read_unpoisoned()
            .datasets
            .get(name)
            .cloned()
            .and_then(|e| ogc::data_version(&self.state, &e));
        MapWatch {
            made: version,
            seen: version,
        }
    }

    /// Warnings about the names from before the rename to TripleTrail that the dataset `name`
    /// still uses (#955): in the shape files of its shapes folder, and as the names of its
    /// graphs. Each names the file or graph and how to carry it over.
    pub fn old_names(&self, name: &str) -> Vec<String> {
        let entry = self
            .state
            .registry
            .read_unpoisoned()
            .datasets
            .get(name)
            .cloned();
        entry.map_or_else(Vec::new, |e| shapes::old_names(&self.state, &e))
    }

    /// Serves `engine` as `name`. `location` is its directory, if it has one (shown by
    /// `/$/datasets`, and removed by a detach with `delete-files=true`).
    pub fn attach(&self, name: &str, engine: Engine, location: Option<PathBuf>) {
        let mode = if engine.is_read_only() {
            Mode::ReadOnly
        } else {
            Mode::ReadWrite
        };
        self.attach_as(name, engine, location, mode);
    }

    /// [`Handle::attach`], served as `mode`: [`Mode::ReadOnly`] refuses writes from clients
    /// even if the engine takes them (a read replica's, which only its leader's log writes).
    pub fn attach_as(&self, name: &str, engine: Engine, location: Option<PathBuf>, mode: Mode) {
        let entry = Arc::new(Entry::new(
            name.to_owned(),
            self.state.prepare(name, engine),
            location,
            mode,
        ));
        warm_row_rules(&self.state, &entry);
        crate::shapes::follow_validity(&self.state, &entry);
        on_violation::follow(&self.state, &entry);
        let mut registry = self.state.registry.write_unpoisoned();
        registry.opening.remove(name);
        registry.datasets.insert(name.to_owned(), entry);
    }

    /// Names the datasets and aliases that the program will serve but has not opened yet, for
    /// a server that opens them after it starts listening: each name with the dataset it
    /// means, itself for a dataset and its target for an alias. Until [`Handle::attach`] or
    /// [`Handle::alias`] serves such a name, requests for it answer 503, and so does the
    /// admin API when asked to create, point or remove something under it (#1580). The names that
    /// `.datasets.json` keeps are added, until [`Handle::restore_kept`], which the program
    /// must call then, is done with them.
    pub fn set_opening(&self, names: impl IntoIterator<Item = (String, String)>) {
        let kept = self.state.kept.lock_unpoisoned().names();
        let mut registry = self.state.registry.write_unpoisoned();
        registry.opening.extend(names);
        for (name, dataset) in kept {
            if !registry.datasets.contains_key(&name) && !registry.aliases.contains_key(&name) {
                // As `restore_kept` serves them: a dataset of the start flags comes before the
                // file's entry, and the file's alias before one of the flags.
                if registry.opening(&name) != Some(name.as_str()) {
                    registry.opening.insert(name, dataset);
                }
            }
        }
    }

    /// Takes the datasets that the start flags name, each with its directory, and answers those
    /// that the program must not open: the admin API removed them with their files (a swap with
    /// `release=true&delete-files=true`, or `DELETE …?delete-files=true`), as `.datasets.json`
    /// remembers, and opening them would make them again, empty (#1818). One whose directory
    /// holds a store again is served. Call it before [`Handle::set_opening`].
    pub fn removed_since(
        &self,
        flags: Vec<(String, std::path::PathBuf)>,
    ) -> std::collections::BTreeSet<String> {
        self.state.kept.lock_unpoisoned().flags(flags)
    }

    /// Serves the datasets and aliases made through the admin API that the server's
    /// `--location` keeps in `.datasets.json` (#1570). Call it once the start flags' datasets
    /// are served: a dataset of theirs wins over the file. A dataset whose directory is gone,
    /// or an alias whose target is not served, is left out with a warning. Answers the names
    /// of the datasets it served; an error is a file this release cannot read.
    pub fn restore_kept(&self) -> Result<Vec<String>, String> {
        kept::restore(self)
    }

    /// The dataset the alias `alias` points at, if there is one.
    pub fn alias_target(&self, alias: &str) -> Option<String> {
        self.state
            .registry
            .read_unpoisoned()
            .aliases
            .get(alias)
            .map(|a| a.target.clone())
    }

    /// Points the alias `alias` at the dataset `target`.
    pub fn alias(&self, alias: &str, target: &str) {
        let mut registry = self.state.registry.write_unpoisoned();
        registry.opening.remove(alias);
        registry.aliases.insert(
            alias.to_owned(),
            admin::Alias {
                target: target.to_owned(),
                since: SystemTime::now(),
                previous: None,
            },
        );
    }

    /// While `true`, `/$/ready` answers 503.
    pub fn set_starting(&self, starting: bool) {
        self.state.starting.store(starting, Ordering::Relaxed);
    }

    /// Asks a server in [`Server::run_until_stopped`] or [`Server::run_until_signal`] to shut
    /// down gracefully.
    pub fn stop(&self) {
        self.state.stop_requested.store(true, Ordering::Relaxed);
    }

    /// Takes the lease of `backend` for the dataset `name`, which this server serves writable
    /// from a directory, and from then on takes its writes only while it holds the lease
    /// (#778, see [`failover`]). The epoch is above the one in the dataset's `EPOCH` file and
    /// written there. Answers the epoch.
    #[cfg(feature = "replication")]
    pub fn fence(
        &self,
        name: &str,
        backend: Arc<dyn failover::LeaseBackend>,
        timing: failover::Timing,
    ) -> Result<failover::Epoch, String> {
        replication::fence(&self.state, name, backend, timing)
    }

    /// Gives up the lease [`Handle::fence`] took for the dataset `name`: its writes are taken
    /// as before.
    #[cfg(feature = "replication")]
    pub fn unfence(&self, name: &str) {
        if let Some(lease) = self.state.leases.lock_unpoisoned().remove(name) {
            lease.release();
        }
    }

    /// The dataset `name` takes no writes (`503`) until [`failover::watch`] takes it into its
    /// failover cluster (#781): a member that starts serves its datasets before that, and a
    /// write taken then, with no lease, would be one the cluster does not know of.
    #[cfg(feature = "replication")]
    pub fn join_failover_later(&self, name: &str) {
        self.state
            .failover_pending
            .lock_unpoisoned()
            .insert(name.to_owned());
    }
}

impl Server {
    /// Binds `address` (e.g. `127.0.0.1:7878`, port 0 for any) to serve `datasets` by name.
    pub fn bind(
        address: &str,
        datasets: impl IntoIterator<Item = (String, Engine)>,
        #[cfg_attr(not(feature = "remote-service"), expect(unused_mut))] mut options: Options,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        rdf_body::watch_parsers();
        // Row-level policies are enforced in the enterprise build whatever the licence says
        // (#818): before the policies are read, so that files with row rules load.
        #[cfg(feature = "enterprise")]
        tripletrail_enterprise::rows::install();
        // The datasets and aliases the admin API made before a restart (#1570), read before
        // any request can change them: a change written before they are served keeps them.
        let kept = match &options.location {
            Some(location) => kept::Book::read(location)?,
            None => kept::Book::default(),
        };
        let listener = std::net::TcpListener::bind(address)
            .map_err(|e| format!("cannot listen on {address}: {}", io_message(&e)))?;
        set_nodelay(&listener);
        let loopback = listener.local_addr()?.ip().is_loopback();
        #[cfg(feature = "tls")]
        let mut tls_listener = None;
        let (http_listener, public) = match (&options.tls_cert, &options.tls_key) {
            (None, None) => (listener, None),
            (Some(_), None) | (None, Some(_)) => {
                return Err("--tls-cert and --tls-key go together".into());
            }
            #[cfg(not(feature = "tls"))]
            (Some(_), Some(_)) => {
                return Err("this build has no TLS: build with the feature tls".into());
            }
            #[cfg(feature = "tls")]
            (Some(_), Some(_)) => {
                // TLS on the public address, relayed to the HTTP server on a loopback port.
                let public = listener.local_addr()?;
                let inner = std::net::TcpListener::bind("127.0.0.1:0")?;
                set_nodelay(&inner);
                tls_listener = Some(listener);
                (inner, Some(public))
            }
        };
        let http = tiny_http::Server::from_listener_with_idle(
            http_listener,
            None,
            options.keep_alive_timeout,
        )?;
        let threads = options.threads.max(1);
        #[cfg(feature = "remote-service")]
        {
            let addresses = public.into_iter().chain(http.server_addr().to_ip());
            options.remote_services.calls =
                tripletrail::remote::CallLimit::of_server(threads, options.service_max_calls);
            options.remote_services.own = Some(Arc::new(tripletrail::remote::OwnServer::new(
                addresses.collect(),
                &options.allowed_hosts,
                &options.base_path,
                threads,
            )));
        }
        let auth = options
            .auth_config
            .as_deref()
            .map(|path| {
                auth::Auth::load(
                    path,
                    options.update_token.as_deref(),
                    options.admin_token.as_deref(),
                )
            })
            .transpose()?;
        let limits = options
            .limits
            .as_deref()
            .map(limits::LimitsFile::load)
            .transpose()?;
        #[cfg(feature = "tls")]
        let tls = match (&options.tls_cert, &options.tls_key, tls_listener) {
            (Some(cert), Some(key), Some(listener)) => {
                let tls = Arc::new(tls::Tls::load(cert, key)?);
                let inner = http
                    .server_addr()
                    .to_ip()
                    .ok_or("--tls-cert: the HTTP listener has no IP address")?;
                tls.serve(listener, inner, options.keep_alive_timeout);
                Some(tls)
            }
            _ => None,
        };
        let workspaces = workspace::Workspaces::open(&options)?;
        #[cfg(feature = "enterprise")]
        let audit = match &options.audit_log {
            Some(path) => {
                // A new audit log needs a licence that covers audit; one that is running goes
                // on without (enterprise #228). Checked before anything is shipped.
                let status = options.license_status();
                tripletrail_enterprise::audit::may_start(path, &status)?;
                let ship = options
                    .audit_syslog
                    .as_deref()
                    .map(tripletrail_enterprise::syslog::Shipper::start)
                    .transpose()?;
                let log = tripletrail_enterprise::audit::Log::open_licensed(path, ship, &status)?;
                if options.audit_required {
                    log.require()
                        .map_err(|e| format!("--audit-required: {e}"))?;
                }
                Some(log)
            }
            None => None,
        };
        #[cfg(feature = "otel")]
        let tracer = options
            .otlp
            .endpoint
            .is_some()
            .then(|| otel::Tracer::start(options.otlp.clone()))
            .transpose()?;
        #[cfg(feature = "postgres")]
        let fx =
            (!options.database_sources.is_empty()).then(|| options.database_sources.fx_config());
        let server = Self {
            http: Arc::new(http),
            public,
            state: Arc::new(State {
                #[cfg(feature = "enterprise")]
                audit,
                #[cfg(feature = "otel")]
                tracer,
                registry: RwLock::default(),
                options,
                tasks: Tasks::default(),
                mcp_pages: mcp::Pages::default(),
                kept: std::sync::Mutex::new(kept),
                compaction: auto_compact::Running::default(),
                starting: AtomicBool::new(false),
                stopping: AtomicBool::new(false),
                stop_requested: AtomicBool::new(false),
                in_flight: AtomicUsize::new(0),
                started: SystemTime::now(),
                auth,
                loopback,
                limits,
                #[cfg(feature = "tls")]
                tls,
                callers: Arc::default(),
                rdf4j: rdf4j::Rdf4j::default(),
                workspaces,
                #[cfg(feature = "postgres")]
                fx,
                #[cfg(feature = "replication")]
                replicas: std::sync::Mutex::default(),
                #[cfg(feature = "replication")]
                replica_waits: AtomicUsize::new(0),
                #[cfg(feature = "replication")]
                acks: replication::Acks::default(),
                #[cfg(feature = "replication")]
                sync_waiters: AtomicUsize::new(0),
                #[cfg(feature = "replication")]
                leases: std::sync::Mutex::default(),
                #[cfg(feature = "replication")]
                failover_pending: std::sync::Mutex::default(),
                #[cfg(feature = "replication")]
                failover: std::sync::Mutex::default(),
            }),
            threads,
        };
        #[cfg(feature = "git")]
        shapes_git::watch(Arc::downgrade(&server.state));
        if server.state.options.auto_compact.enabled {
            auto_compact::watch(Arc::downgrade(&server.state));
        }
        let handle = server.handle();
        for (name, engine) in datasets {
            handle.attach(&name, engine, None);
        }
        Ok(server)
    }

    /// A handle to add datasets while the server runs.
    pub fn handle(&self) -> Handle {
        Handle {
            state: Arc::clone(&self.state),
        }
    }

    /// The server's settings.
    pub fn options(&self) -> &Options {
        &self.state.options
    }

    /// Whether callers are identified (`--auth-config`): without it, reads are open.
    pub fn has_auth(&self) -> bool {
        self.state.auth.is_some()
    }

    /// What anyone who reaches the server may change without credentials (#401, decision
    /// record 0004): `None` with `--auth-config` or both tokens. The one place that works it
    /// out, from the server's start-up settings, which do not change while it runs.
    pub fn open_for_changes(&self) -> Option<OpenFor> {
        OpenFor::of(
            self.has_auth(),
            self.state.options.update_token.is_some(),
            self.state.options.admin_token.is_some(),
        )
    }

    /// Whether users sign in with passwords (HTTP Basic, #825).
    pub fn has_password_users(&self) -> bool {
        self.state.auth.as_ref().is_some_and(auth::Auth::has_users)
    }

    /// Why row-level policies in use cannot be changed now (#818): `None` when no policy has
    /// row rules, or they can be changed.
    pub fn row_policies_warning(&self) -> Option<String> {
        let in_use = self
            .state
            .auth
            .as_ref()
            .is_some_and(auth::Auth::has_row_rules);
        in_use
            .then(|| row_policies::editable(&self.state.options).err())
            .flatten()
    }

    /// The address the server listens on.
    #[allow(
        clippy::expect_used,
        reason = "bind() listens on a TCP address, which is always an IP address"
    )]
    pub fn address(&self) -> SocketAddr {
        self.public.unwrap_or_else(|| {
            self.http
                .server_addr()
                .to_ip()
                .expect("listening on an IP address")
        })
    }

    fn workers(&self) -> Vec<thread::JoinHandle<()>> {
        // Writes that take a dataset's writer lock run on threads of their own, as many as the
        // workers, and wait in a queue for them (#1036): such a write waits for the writes
        // before it, which a kept entailment makes long, and would hold a worker meanwhile;
        // with every worker so held, reads queued behind writes instead of answering from the
        // last commit.
        let (writes, queue) = mpsc::channel::<(Request, Running)>();
        let writes = Arc::new(writes);
        let queue = Arc::new(Mutex::new(queue));
        // Threads held by a client on a slow line get stand-ins (enterprise #275).
        tiny_http::on_client_wait(crew::client_wait);
        tiny_http::on_unread_body(crew::unread_body);
        let (readers, writers) = (Arc::<Crew>::default(), Arc::<Crew>::default());
        let mut threads: Vec<_> = (0..self.threads)
            .map(|_| {
                let (queue, state) = (Arc::clone(&queue), Arc::clone(&self.state));
                let writers = Arc::clone(&writers);
                spawn_deep(move || answer_writes(&queue, &state, writers.join()))
            })
            .collect();
        // Neither these writes nor the requests answered at once wait for a worker (ent#251):
        // slow reads that hold them all hold up nothing else. Held weakly: an open connection
        // must not keep the write threads, nor the state with its stores, after the server.
        let (state, to_writers) = (Arc::downgrade(&self.state), Arc::downgrade(&writes));
        self.http.set_front(move |request| {
            let Some(state) = state.upgrade() else {
                return Some(request);
            };
            if state.stopping.load(Ordering::Relaxed) {
                return Some(request);
            }
            if answered_at_once(&request) {
                // On a thread of its own, one at most per connection.
                run_deep(move || {
                    let _ = panic::catch_unwind(AssertUnwindSafe(|| handle(&state, request)));
                });
                return None;
            }
            if takes_writer_lock(&request)
                && let Some(writes) = to_writers.upgrade()
            {
                let running = Running::new(&state);
                return match writes.send((request, running)) {
                    Ok(()) => None,
                    Err(mpsc::SendError((request, _))) => Some(request),
                };
            }
            Some(request)
        });
        threads.extend((0..self.threads).map(|_| {
            let (http, state) = (Arc::clone(&self.http), Arc::clone(&self.state));
            let (writes, readers) = (Arc::clone(&writes), Arc::clone(&readers));
            spawn_deep(move || answer_requests(&http, &state, &writes, readers.join()))
        }));
        let (http, state) = (Arc::clone(&self.http), Arc::clone(&self.state));
        threads.push(spawn_deep(move || {
            let mut looked = Instant::now();
            let mut next = crew::LOOK_EVERY;
            while !state.stopping.load(Ordering::Relaxed) {
                thread::sleep(next);
                let elapsed = looked.elapsed();
                looked = Instant::now();
                let missing = (readers.missing(elapsed), writers.missing(elapsed));
                // The stand-ins may be held at once, by more clients of the same kind.
                next = match missing {
                    (0, 0) => crew::LOOK_EVERY,
                    _ => crew::LOOK_AGAIN,
                };
                for _ in 0..missing.0 {
                    let (http, state) = (Arc::clone(&http), Arc::clone(&state));
                    let writes = Arc::clone(&writes);
                    stand_in(&readers, move |member| {
                        answer_requests(&http, &state, &writes, member);
                    });
                }
                for _ in 0..missing.1 {
                    let (queue, state) = (Arc::clone(&queue), Arc::clone(&state));
                    stand_in(&writers, move |member| {
                        answer_writes(&queue, &state, member);
                    });
                }
            }
            // The write threads end once nobody can send them a write. A shutdown waits for
            // this thread, and so for the stand-ins.
            drop(writes);
            while !(readers.alone() && writers.alone()) {
                thread::sleep(Duration::from_millis(10));
            }
        }));
        threads
    }

    /// Answers requests until the process ends.
    pub fn run(self) {
        for w in self.workers() {
            let _ = w.join();
        }
    }

    /// Answers requests on background threads.
    pub fn spawn(self) {
        thread::spawn(move || self.run());
    }

    /// Answers requests until SIGTERM (or Ctrl-C), then shuts down gracefully: `/$/ready`
    /// answers 503 and no new request is taken, running requests get up to
    /// [`Options::shutdown_grace`] to finish, and read-write datasets on disk are
    /// checkpointed. Returns when that is done.
    pub fn run_until_signal(self) {
        let handle = self.handle();
        if let Err(e) = ctrlc::set_handler(move || handle.stop()) {
            eprintln!("no signal handler ({e}); the server stops only when killed");
        }
        self.run_until_stopped();
    }

    /// Answers requests until [`Handle::stop`] is called, then shuts down gracefully as
    /// [`Server::run_until_signal`] does.
    pub fn run_until_stopped(self) {
        let workers = self.workers();
        while !self.state.stop_requested.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(50));
        }
        eprintln!("shutting down: finishing running requests");
        self.shutdown(workers);
    }

    /// Stops taking requests, waits for running ones (up to the grace period), and
    /// checkpoints the read-write datasets written to since their last checkpoint.
    pub fn stop(self) {
        self.shutdown(Vec::new());
    }

    fn shutdown(self, workers: Vec<thread::JoinHandle<()>>) {
        let state = &self.state;
        state.stopping.store(true, Ordering::Relaxed);
        // The port first (#878): a server started in its place can listen at once, while the
        // requests running here finish.
        self.http.close_listener();
        // The leases go first: a write still running is not acknowledged after this, and
        // another member can take over at once rather than after the time to live (#779).
        #[cfg(feature = "replication")]
        for lease in state.leases.lock_unpoisoned().values() {
            lease.release();
        }
        let deadline = Instant::now() + state.options.shutdown_grace;
        while state.in_flight.load(Ordering::Relaxed) > 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        let left = state.in_flight.load(Ordering::Relaxed);
        if left > 0 {
            eprintln!("{left} requests still running after the grace period");
        }
        #[cfg(feature = "replication")]
        replication::stop_followers(state);
        // The last requests' spans, before the process ends.
        #[cfg(feature = "otel")]
        if let Some(tracer) = &state.tracer {
            tracer.flush(Duration::from_secs(5));
        }
        let entries: Vec<Arc<Entry>> = state
            .registry
            .read_unpoisoned()
            .datasets
            .values()
            .cloned()
            .collect();
        for entry in entries {
            if entry.mode == Mode::ReadWrite
                && let tripletrail::store::Dataset::TripleTrail(store) = entry.engine.store()
                && store.is_persistent()
                && let Err(e) = store.checkpoint_if_changed()
            {
                eprintln!("checkpoint of {}: {e}", entry.name);
            }
            // The spatial index that checkpoint saves, written after it (#491).
            entry.engine.wait_for_saved_index();
        }
        if left == 0 {
            for w in workers {
                let _ = w.join();
            }
        }
        state.workspaces.remove_temporary();
    }
}

/// The default of [`Options::tile_max_age`] (`--tile-max-age`, #869): an hour, what tile
/// servers on PostGIS commonly send.
pub const DEFAULT_TILE_MAX_AGE: u64 = 3600;

/// The default of [`Options::map_timeout`] (`--map-timeout`, #878): about what PostGIS-backed
/// tile servers give a statement.
pub const DEFAULT_MAP_TIMEOUT: Duration = Duration::from_secs(60);

/// The message of a request that ran past its timeout.
pub(crate) const TIMED_OUT: &str = "The operation took longer than its timeout";

/// An error answered as `text/plain`.
#[derive(Debug)]
pub(crate) struct HttpError(pub(crate) u16, pub(crate) String);

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.0, self.1)
    }
}

impl HttpError {
    pub(crate) fn bad_request(message: impl Into<String>) -> Self {
        Self(400, message.into())
    }
}

/// The file named by a store error for a file that failed its check (`StoreError::Corrupt`
/// with a file, not an unknown term id).
fn damaged_file(message: &str) -> Option<&str> {
    message
        .split_once("corrupt store file ")
        .map(|(_, f)| f.trim())
        .filter(|f| !f.starts_with("unknown term"))
}

impl HttpError {
    /// A write to a store whose files failed their check (#436): 503, naming the file. The
    /// dataset still answers queries; it takes writes again once restored from a backup.
    fn damaged(message: &str) -> Self {
        let file = damaged_file(message).unwrap_or(message);
        Self(
            503,
            format!(
                "The dataset's store file {file} is damaged (it does not match its checksum): \
                 the dataset answers queries but refuses writes until it is restored from a backup"
            ),
        )
    }
}

/// Whether the store refused a commit past the request's write grant (DR 0020).
fn past_the_grant(e: &tripletrail::store::DatasetError) -> bool {
    use tripletrail::store::{DatasetError, StoreError, UpdateError};
    matches!(
        e,
        DatasetError::Store(StoreError::Forbidden(_))
            | DatasetError::StoreUpdate(UpdateError::Store(StoreError::Forbidden(_)))
    )
}

/// A fault of the server that says its disk is full is a 507, as a write over the dataset's own
/// quota is, and says what to do.
fn disk_full(status: u16, message: String) -> (u16, String) {
    // As Linux and macOS, and Windows, say it, and Rust for an error without a system's code.
    let full = [
        "No space left on device",
        "Disk quota exceeded",
        "not enough space on the disk",
        "no storage space",
    ];
    if status != 500 || !full.iter().any(|f| message.contains(f)) {
        return (status, message);
    }
    // See `persist::Durable` in the store.
    let then = if message.contains("an earlier write to the write-ahead log failed") {
        "free space on it, then restart the server"
    } else {
        "free space on it, then write again"
    };
    (
        507,
        format!(
            "The server's disk is full, so nothing was written: {then}; reads still work ({message})"
        ),
    )
}

impl From<tripletrail::Error> for HttpError {
    fn from(e: tripletrail::Error) -> Self {
        if let Some(refused) = on_violation::status(&e) {
            return refused;
        }
        let message = e.to_string();
        match e {
            tripletrail::Error::Syntax(_) | tripletrail::Error::Request(_) => Self(400, message),
            tripletrail::Error::Forbidden(_) => Self(403, message),
            tripletrail::Error::IndexBuilding => Self(503, message),
            tripletrail::Error::Dataset(ref d) if past_the_grant(d) => Self(403, message),
            _ if e.is_bad_service_request() => Self(400, message),
            _ if e.is_refused_service() => Self(503, message),
            _ if message.contains("read-only") => Self(405, "The dataset is read-only".to_owned()),
            _ if message.contains("cancelled") => Self(503, TIMED_OUT.to_owned()),
            _ if message.contains("more memory than its limit") => Self(503, message),
            _ if message.contains("longer than the limit of")
                || message.contains("a regular expression that is too large") =>
            {
                Self(400, message)
            }
            _ if damaged_file(&message).is_some() => Self::damaged(&message),
            // A SERVICE that the server does not call; a remote endpoint that failed is a bad
            // gateway.
            _ if tripletrail::blocked::says_blocked(&message) => Self(403, message),
            // Refused by this server too, for a call in a call to itself.
            _ if message.contains("of the calls to itself") => Self(503, message),
            _ if message.contains("SERVICE <") => Self(502, message),
            // CREATE of a graph that exists, CLEAR or DROP of one that does not: a bad
            // request, as Fuseki answers.
            tripletrail::Error::Update(
                tripletrail::oxigraph::sparql::UpdateEvaluationError::GraphAlreadyExists(_)
                | tripletrail::oxigraph::sparql::UpdateEvaluationError::GraphDoesNotExist(_),
            )
            | tripletrail::Error::Dataset(
                tripletrail::store::DatasetError::Update(
                    tripletrail::oxigraph::sparql::UpdateEvaluationError::GraphAlreadyExists(_)
                    | tripletrail::oxigraph::sparql::UpdateEvaluationError::GraphDoesNotExist(_),
                )
                | tripletrail::store::DatasetError::StoreUpdate(
                    tripletrail::store::UpdateError::GraphDoesNotExist(_),
                ),
            ) => Self(400, message),
            tripletrail::Error::Loader(_)
            | tripletrail::Error::Dataset(tripletrail::store::DatasetError::Loader(_))
            | tripletrail::Error::Dataset(tripletrail::store::DatasetError::Store(
                tripletrail::store::StoreError::Parse(_),
            )) => Self(400, message),
            _ => Self(500, message),
        }
    }
}

impl From<tripletrail::oxigraph::store::StorageError> for HttpError {
    fn from(e: tripletrail::oxigraph::store::StorageError) -> Self {
        Self(500, e.to_string())
    }
}

impl From<tripletrail::store::DatasetError> for HttpError {
    fn from(e: tripletrail::store::DatasetError) -> Self {
        let e = tripletrail::Error::Dataset(e);
        if let Some(refused) = on_violation::status(&e) {
            return refused;
        }
        let tripletrail::Error::Dataset(e) = e else {
            return e.into();
        };
        match e {
            tripletrail::store::DatasetError::Store(tripletrail::store::StoreError::ReadOnly) => {
                Self(405, "The dataset is read-only".to_owned())
            }
            tripletrail::store::DatasetError::Loader(_) => Self(400, e.to_string()),
            _ if past_the_grant(&e) => Self(403, e.to_string()),
            _ if damaged_file(&e.to_string()).is_some() => Self::damaged(&e.to_string()),
            _ => Self(500, e.to_string()),
        }
    }
}

impl From<std::io::Error> for HttpError {
    fn from(e: std::io::Error) -> Self {
        Self(400, e.to_string())
    }
}

type Body = Box<dyn Read>;

/// A body that lets its permits (the caller's turn, the turn on the dataset) go once it is
/// read to its end: at its declared length, or at the end of the reader, so before its last
/// bytes are handed on to be written.
struct ReleaseAtEnd {
    body: Body,
    /// The bytes still to come, when the length is known.
    left: Option<usize>,
    permit: Option<limits::CallerPermit>,
    turn: Option<limits::Permit>,
}

impl Read for ReleaseAtEnd {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.body.read(buf)?;
        if let Some(left) = &mut self.left {
            *left = left.saturating_sub(n);
        }
        if (n == 0 && !buf.is_empty()) || self.left == Some(0) {
            self.permit = None;
            self.turn = None;
        }
        Ok(n)
    }
}

pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) content_type: Option<String>,
    pub(crate) body: Body,
    pub(crate) length: Option<usize>,
    pub(crate) headers: Vec<(&'static str, String)>,
}

/// The body of a successful SPARQL update: Fuseki's.
const UPDATE_SUCCEEDED: &str = "<html>\n<head>\n</head>\n<body>\n<h1>Success</h1>\n<p>\nUpdate succeeded\n</p>\n</body>\n</html>\n";

impl Reply {
    pub(crate) fn empty(status: u16) -> Self {
        Self {
            status,
            content_type: None,
            body: Box::new(std::io::empty()),
            length: Some(0),
            headers: Vec::new(),
        }
    }

    pub(crate) fn bytes(status: u16, content_type: &str, data: Vec<u8>) -> Self {
        Self {
            status,
            content_type: Some(content_type.to_owned()),
            length: Some(data.len()),
            body: Box::new(std::io::Cursor::new(data)),
            headers: Vec::new(),
        }
    }

    /// A body written by `write` on another thread while it is being sent. An error before
    /// anything of the body is ready is the answer's status; a later one cuts the body off, so
    /// that a client doesn't take it for a whole one (#2052).
    pub(crate) fn stream(
        content_type: &str,
        write: impl FnOnce(&mut dyn Write) -> std::io::Result<()> + Send + 'static,
    ) -> Result<Self, HttpError> {
        let (mut pipe, writer) = std::io::pipe()?;
        // Stays an error when `write` panics.
        let outcome = Arc::new(Mutex::new(Err(std::io::Error::other(
            "the answer ended before it was complete",
        ))));
        let written = outcome.clone();
        run_deep(move || {
            let mut buffered = std::io::BufWriter::with_capacity(64 * 1024, writer);
            // An error here is a timeout, the client leaving, or data the format can't hold.
            let result = write(&mut buffered).and_then(|()| buffered.flush());
            *written.lock_unpoisoned() = result;
            // Without writing what is left in the buffer after an error. This closes the pipe,
            // after the outcome is set.
            drop(buffered.into_parts());
        });
        let mut first = vec![0; 8 * 1024];
        let n = pipe.read(&mut first)?;
        first.truncate(n);
        if n == 0 {
            std::mem::replace(&mut *outcome.lock_unpoisoned(), Ok(())).map_err(io_to_http)?;
        }
        let reader = std::io::Cursor::new(first).chain(Streamed { pipe, outcome });
        Ok(Self {
            status: 200,
            content_type: Some(content_type.to_owned()),
            body: Box::new(reader),
            length: None,
            headers: Vec::new(),
        })
    }
}

/// The rest of a [`Reply::stream`]: at the end of the pipe, whether that is the whole body.
struct Streamed {
    pipe: std::io::PipeReader,
    outcome: Arc<Mutex<std::io::Result<()>>>,
}

impl Read for Streamed {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.pipe.read(buf)?;
        if n == 0 && !buf.is_empty() {
            std::mem::replace(&mut *self.outcome.lock_unpoisoned(), Ok(()))?;
        }
        Ok(n)
    }
}

/// A response header, or `None` (and a log line) for one tiny_http refuses, such as a value
/// with a character outside ASCII: the answer goes out without it rather than not at all.
fn header(name: &str, value: &str) -> Option<Header> {
    match Header::from_bytes(name.as_bytes(), value.as_bytes()) {
        Ok(h) => Some(h),
        Err(()) => {
            eprintln!("left out the response header {name}: its value is not valid in HTTP");
            None
        }
    }
}

/// An answer the server cannot give for a reason of its own: a 500, rather than a panic.
pub(crate) fn internal(what: &str) -> HttpError {
    HttpError(500, format!("Internal error: {what}"))
}

/// `s` as a JSON string literal, quotes and escapes included.
pub(crate) fn json_string(s: &str) -> String {
    serde_json::Value::from(s).to_string()
}

/// Answers smaller than this go as they are: gzip would save little on them.
const GZIP_FROM: usize = 1024;

/// Answers of at least this many bytes are gzipped harder (see [`gzipped`]).
const BIG_BODY: usize = 1 << 20;

/// `reply` gzipped, for a client that accepts it (#261): the map's tiles, facets and searches
/// and the OGC API's answers, which a browser fetches by the hundred. RINF Atlas sends its
/// tiles gzipped too: a quarter to a fifth of their bytes. A body of unknown length (a
/// stream) or one already encoded goes as it is.
pub(crate) fn gzipped(request: &Request, mut reply: Reply) -> Reply {
    reply.headers.push(("Vary", "Accept-Encoding".to_owned()));
    let encoded = reply
        .headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("Content-Encoding"));
    if !accepts_gzip(request) || encoded || reply.length.is_none_or(|n| n < GZIP_FROM) {
        return reply;
    }
    let mut data = Vec::with_capacity(reply.length.unwrap_or_default());
    if reply.body.read_to_end(&mut data).is_err() {
        return Reply::bytes(500, "text/plain", b"The answer could not be read".to_vec());
    }
    let body = match gzip(&data) {
        Some(zipped) => {
            reply.headers.push(("Content-Encoding", "gzip".to_owned()));
            zipped
        }
        None => data,
    };
    reply.length = Some(body.len());
    reply.body = Box::new(std::io::Cursor::new(body));
    reply
}

/// Whether the client takes a gzipped answer (`Accept-Encoding`: `gzip` or `*`, not at `q=0`).
pub(crate) fn accepts_gzip(request: &Request) -> bool {
    request_header(request, "Accept-Encoding").is_some_and(|v| {
        v.split(',').any(|e| {
            let mut parts = e.split(';');
            let coding = parts.next().unwrap_or_default().trim();
            let refused = parts.any(|p| {
                p.trim()
                    .strip_prefix("q=")
                    .and_then(|q| q.trim().parse::<f32>().ok())
                    == Some(0.0)
            });
            (coding.eq_ignore_ascii_case("gzip") || coding == "*") && !refused
        })
    })
}

/// `data` gzipped as [`gzipped`] sends it, when that is smaller (and it is worth it: at least
/// [`GZIP_FROM`] bytes).
pub(crate) fn gzip(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < GZIP_FROM {
        return None;
    }
    // Level 3: RINF's nine z6 tiles (1,239 KB) take 14 ms and come to 488 KB. Level 1 (the
    // `fast` one) gives 659 KB, level 6 482 KB in 25 ms; a tile from the cache is sent in a
    // few milliseconds. A body of a megabyte or more (a page of features) takes level 5: 7,281
    // tracks of RINF Austria (48.5 MB) come to 5.6 MB in 231 ms, where level 3 gives 6.1 MB in
    // 199 ms and level 6 5.5 MB in 357 ms (#316).
    let level = if data.len() >= BIG_BODY { 5 } else { 3 };
    let mut gz = flate2::write::GzEncoder::new(
        Vec::with_capacity(data.len() / 4),
        flate2::Compression::new(level),
    );
    match gz.write_all(data).and_then(|()| gz.finish()) {
        Ok(zipped) if zipped.len() < data.len() => Some(zipped),
        _ => None,
    }
}

/// Answers `value` as JSON.
pub(crate) fn json_reply(status: u16, value: &serde_json::Value) -> Reply {
    Reply::bytes(status, "application/json", value.to_string().into_bytes())
}

/// What a request was about, filled in while it is routed: for the statistics and the
/// request log. It holds the dataset while the response is sent, so a detach waits for it.
#[derive(Default)]
struct Context {
    /// The request's spans (#220), when it is traced.
    #[cfg(feature = "otel")]
    trace: Option<otel::Trace>,
    dataset: Option<Arc<Entry>>,
    /// `TripleTrail-Min-Version`: on a read replica, the request waits until the replica has
    /// applied the leader's log that far (read your writes, #217).
    min_version: Option<String>,
    operation: Option<Operation>,
    /// The query or update text.
    text_hash: Option<u64>,
    /// The query or update text itself, kept only for the slow query log and a workspace's
    /// history.
    text: Option<String>,
    /// Keep `text` whatever the slow query log: for a workspace's history.
    keep_text: bool,
    /// The query hints of the text (`#pragma tt.…`, #238), logged so that the queries the
    /// planner gets wrong are found.
    hints: Option<tripletrail::Hints>,
    /// The steps of a map, OGC, REST, GraphQL or search request, for the slow query log
    /// (#885): kept only with `--slow-query-ms`.
    steps: Option<slow_log::Steps>,
    /// Who is calling, when authentication is configured.
    caller: Option<auth::Caller>,
    /// The answer leaves the server's version out ([`admin::hides_version`]).
    hides_version: bool,
    /// With `X-TripleTrail-View-As`, the admin who sent the request: `caller` is then the one
    /// viewed as.
    viewer: Option<auth::Caller>,
    /// What the caller may do with the dataset, once one is chosen.
    access: Option<auth::Access>,
    /// The graphs the caller may read, when it may read only some (#201).
    readable: Option<tripletrail::ReadableGraphs>,
    /// The graphs the caller may write, when it may write only some (#201): add to, with
    /// `sg:appendGraph` too (#1520).
    writable: Option<tripletrail::ReadableGraphs>,
    /// The graphs the caller may remove triples from, when it may add to more (#1520).
    deletable: Option<tripletrail::ReadableGraphs>,
    /// The caller's write grants when they are limited (#201, #1520), whatever the route:
    /// the store checks every commit of the request against them (DR 0020). Unlike
    /// `writable` and `deletable`, which a route that checks graph by graph sets, this is
    /// always set for such a caller.
    write_grant: Option<WriteSets>,
    /// The row rules that apply to the caller (#202), compiled with the query.
    row_rules: Option<tripletrail::RowRules>,
    /// The chosen dataset's limits.
    limits: limits::Limits,
    /// The request's turn on its dataset, held until the answer is read to its end.
    permit: Option<limits::Permit>,
    /// The caller's turn, held until the answer is read to its end.
    caller_permit: Option<limits::CallerPermit>,
    /// For a 429: when to retry, in seconds.
    retry_after: Option<u64>,
    /// The answer depends on `Accept` (the OGC API's HTML pages): errors say so too.
    vary_accept: bool,
    /// Checked by [`protocol`] once it knows the request is an update, before the caller's
    /// write access: an overlay workspace's (#406) owner check and change cap.
    update_gate: Option<UpdateGate>,
    /// The budget the request ran into, if any (#189): for `/$/metrics`.
    trip: Option<metrics::Trip>,
    /// The request reads a dataset (its `operation` is a read) but changes something else,
    /// such as a workspace: the audit log records it (#207).
    changes: bool,
    /// What the request's writes did to each graph, when the audit log counts them (#207):
    /// `None` when a write could not be counted (a bulk load).
    #[cfg(feature = "enterprise")]
    graph_changes: Option<Vec<tripletrail::GraphChanges>>,
    /// What a request under `/$/access` changes, for the audit log (enterprise #262).
    access_change: access_change::Changed,
}

/// The graphs a caller may add to and remove from; `None`, any.
#[derive(Clone)]
struct WriteSets {
    insert: Option<tripletrail::ReadableGraphs>,
    remove: Option<tripletrail::ReadableGraphs>,
}

impl Context {
    /// Whether the caller may write only some graphs (#201) or only add to some or all (#1520):
    /// `writable` alone is `None` under `sg:appendAllGraphs`, so routes ask this instead.
    fn limited_write(&self) -> bool {
        self.writable.is_some() || self.deletable.is_some()
    }

    /// Whether the caller reads the whole dataset, so that what a write says of it tells them
    /// nothing new.
    pub(crate) fn reads_all(&self) -> bool {
        self.readable.is_none()
            && self.row_rules.is_none()
            && self.access.as_ref().is_none_or(|a| a.read)
    }
}

/// What lets an update through to a store that is not a dataset (see [`Context::update_gate`]).
pub(crate) struct UpdateGate {
    /// Whether the caller may change the store; when it may, it writes as a writer.
    pub(crate) allowed: Result<(), HttpError>,
    /// The quads the store changed so far, at most, and how many it may change.
    pub(crate) changes: usize,
    pub(crate) max: usize,
}

/// How long a thread waits for a request before it looks whether it is still needed.
const LOOK_UP_EVERY: Duration = Duration::from_millis(250);

/// Runs `work` on a thread of its own as one of the stand-ins of `crew`.
fn stand_in(crew: &Arc<Crew>, work: impl FnOnce(crew::Member) + Send + 'static) {
    let member = Arc::clone(crew);
    // No thread to be had: the next look tries again.
    if panic::catch_unwind(AssertUnwindSafe(|| {
        run_deep(move || work(member.stand_in()));
    }))
    .is_err()
    {
        crew.not_started();
    }
}

/// What a worker does: answers requests until the server stops, or a stand-in until it is no
/// longer needed.
fn answer_requests(
    http: &tiny_http::Server,
    state: &Arc<State>,
    writes: &mpsc::Sender<(Request, Running)>,
    mut member: crew::Member,
) {
    while !state.stopping.load(Ordering::Relaxed) && !member.dismissed() {
        match http.recv_timeout(LOOK_UP_EVERY) {
            Ok(Some(request)) if takes_writer_lock(&request) => {
                // Counted in flight from here on, so that a shutdown waits for it.
                let running = Running::new(state);
                if let Err(mpsc::SendError((request, running))) = writes.send((request, running)) {
                    member.work(|| handle(state, request));
                    drop(running);
                }
            }
            Ok(Some(request)) => {
                // `handle` answers a panic itself; this keeps the worker alive should sending
                // the answer panic too.
                let answer = || member.work(|| handle(state, request));
                let _ = panic::catch_unwind(AssertUnwindSafe(answer));
            }
            Ok(None) => {}
            Err(_) => break,
        }
    }
}

/// What a write thread does: answers the writes in `queue` until every worker has ended and
/// the queue is empty, or a stand-in until it is no longer needed.
fn answer_writes(
    queue: &Mutex<mpsc::Receiver<(Request, Running)>>,
    state: &Arc<State>,
    mut member: crew::Member,
) {
    while !member.dismissed() {
        // Taken in a statement of its own: the queue's lock is let go before the write runs, so
        // the write threads run writes at the same time.
        let next = queue.lock_unpoisoned().recv_timeout(LOOK_UP_EVERY);
        let (request, running) = match next {
            Ok(next) => next,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let answer = || member.work(|| handle(state, request));
        let _ = panic::catch_unwind(AssertUnwindSafe(answer));
        drop(running);
    }
}

/// Counts a request as running until dropped.
struct InFlight<'a>(&'a AtomicUsize);

/// A write handed to the write threads, counted in flight from the hand-over on, so that a
/// shutdown while it waits in their queue waits for it.
struct Running(Arc<State>);

impl Running {
    fn new(state: &Arc<State>) -> Self {
        state.in_flight.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(state))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Who asks an address that answers everyone but tells some more (`/$/ready`, enterprise #256):
/// `None` without an identity that the rest of the server accepts, never an error.
fn caller_if_known(state: &State, request: &Request) -> Option<auth::Caller> {
    let auth = state.auth.as_ref()?;
    let header = |name: &str| {
        request
            .headers()
            .iter()
            .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
            .map(|h| h.value.as_str().to_owned())
    };
    let remote = remote_addr(state, request).map(|a| a.ip());
    let caller = auth.identify(&header, remote).ok()?;
    let caller = auth::view_as(caller, &header).ok()?;
    #[cfg(feature = "enterprise")]
    if !sign_in_licensed(state, &caller) {
        return None;
    }
    Some(caller)
}

/// Whether the licence covers the way the caller signed in: single sign-on needs one (#198).
#[cfg(feature = "enterprise")]
fn sign_in_licensed(state: &State, caller: &auth::Caller) -> bool {
    !matches!(caller.method, auth::Method::Oidc | auth::Method::Session)
        || state
            .options
            .license_status()
            .allows(tripletrail_enterprise::features::SSO)
}

/// Whether `request` is answered without waiting for a worker (ent#251, ent#259): the health
/// checks, which say that the process answers however busy its workers are, and what replicas
/// ask their leader, on which writes with `--sync-replicas` wait.
fn answered_at_once(request: &Request) -> bool {
    use tiny_http::Method;
    if !matches!(request.method(), Method::Get | Method::Head) {
        return false;
    }
    let path = request.url().split(['?', '#']).next().unwrap_or_default();
    let mut segments = path.split('/').filter(|s| !s.is_empty());
    segments.next() == Some("$")
        && match segments.next() {
            Some("ping" | "ready") => segments.next().is_none(),
            Some("role" | "replication") => true,
            _ => false,
        }
}

/// Whether a request to a dataset's own address (`/{ds}`) is one of the Graph Store, for what
/// `/{ds}/data` serves, rather than of the SPARQL Protocol: Jena's connection to a Fuseki
/// server uses that one address for everything (#2087).
///
/// A `GET` of no graph and no query keeps answering the service description, which is one graph,
/// unless its client asks for a format of quads, as Jena does to fetch a dataset.
fn asks_graph_store(request: &Request, params: &Params) -> bool {
    use tiny_http::Method;
    if params.has("query") || params.has("update") {
        return false;
    }
    match request.method() {
        Method::Put | Method::Delete => true,
        Method::Post => posts_rdf(request),
        Method::Get | Method::Head => {
            params.has("default")
                || params.has("graph")
                || match params.get("format").or_else(|| params.get("output")) {
                    Some(_) => false,
                    None => accepted(request)
                        .first()
                        .and_then(|t| rdf_formats::Format::from_media_type(t))
                        .is_some_and(|f| {
                            f.supports_datasets()
                                && !matches!(f, rdf_formats::Format::Rdf(RdfFormat::JsonLd { .. }))
                        }),
                }
        }
        _ => false,
    }
}

/// Whether the body of a `POST` is RDF, or files of it, by its `Content-Type`.
fn posts_rdf(request: &Request) -> bool {
    content_type(request).is_some_and(|t| {
        t == "multipart/form-data" || rdf_formats::Format::from_media_type(&t).is_some()
    })
}

/// Whether `request` takes a dataset's writer lock (#1036), told from its method, path and
/// `Content-Type` alone: a SPARQL update (to `…/update`, or with `Content-Type:
/// application/sparql-update` to `…/sparql` or the dataset), an RDF Patch, a Graph Store write
/// (`…/data`, or the dataset) and a REST API write (`…/api/…`). Other requests, a POST that only reads
/// included, stay on the workers; so does an update sent as a form to `…/sparql`, which only
/// its body tells from a query.
fn takes_writer_lock(request: &Request) -> bool {
    use tiny_http::Method;
    if matches!(
        request.method(),
        Method::Get | Method::Head | Method::Options
    ) {
        return false;
    }
    let path = request.url().split(['?', '#']).next().unwrap_or_default();
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let service = match segments.as_slice() {
        ["$", ..] => return false,
        // The RDF4J API of a dataset called `api` or `ogc`.
        ["repositories", "api" | "ogc", ..] => return false,
        [_, "api", ..] => "api",
        // OGC API Features Part 4 writes (#1087) are REST writes.
        [_, "ogc", ..] => "api",
        [service] | [_, service] => service,
        _ => return false,
    };
    let sparql_update = *request.method() == Method::Post
        && request.headers().iter().any(|h| {
            h.field.equiv("Content-Type")
                && h.value
                    .as_str()
                    .trim_start()
                    .to_ascii_lowercase()
                    .starts_with("application/sparql-update")
        });
    match service {
        "update" | "patch" | "data" | "api" | "data-shape" => true,
        // A dataset's own address, which takes Graph Store writes too (#2087).
        _ if segments.len() == 1 && !routes::DATASET_SERVICES.contains(&service) => {
            sparql_update
                || matches!(request.method(), Method::Put | Method::Delete)
                || (*request.method() == Method::Post && posts_rdf(request))
        }
        _ => segments.len() == 1 && sparql_update,
    }
}

impl<'a> InFlight<'a> {
    fn new(counter: &'a AtomicUsize) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter)
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Reads what is left of the body of a request that sent `Expect: 100-continue`, up to 1 MiB,
/// and says whether the connection may be kept. Such a client sends its body only once the
/// server asks for it; answered without that, the body never comes, and tiny_http would take
/// the next request on the connection as the rest of it (RDF4J's client begins transactions
/// this way). A body left unread past the limit closes the connection instead.
fn finish_expected_body(request: &mut Request) -> bool {
    if !request_header(request, "Expect").is_some_and(|e| e.eq_ignore_ascii_case("100-continue")) {
        return true;
    }
    let mut buffer = [0u8; 8192];
    let mut left = 1usize << 20;
    let mut reader = crew::Body::new(request.as_reader());
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return true,
            Ok(n) if n < left => left -= n,
            _ => return false,
        }
    }
}

/// The most of an answer that is held for a client of HTTP/1.0.
const HELD_FOR_HTTP_10: usize = 64 << 20;

/// `reply` with its length, for a client of HTTP/1.0: such a client is told the length of an
/// answer before the answer, and has no other way to see that one was cut off. So the answer is
/// held until it is whole, which bounds its size.
fn with_length(request: &Request, mut reply: Reply) -> Result<Reply, HttpError> {
    let old = *request.http_version() <= tiny_http::HTTPVersion(1, 0);
    if !old || reply.length.is_some() || *request.method() == Method::Head {
        return Ok(reply);
    }
    let mut held = Vec::new();
    std::io::Read::take(&mut reply.body, HELD_FOR_HTTP_10 as u64 + 1)
        .read_to_end(&mut held)
        .map_err(io_to_http)?;
    if held.len() > HELD_FOR_HTTP_10 {
        return Err(HttpError(
            503,
            format!(
                "The answer is larger than {} MiB, the most for a client of HTTP/1.0: ask over \
                 HTTP/1.1 (behind nginx: proxy_http_version 1.1)",
                HELD_FOR_HTTP_10 >> 20
            ),
        ));
    }
    reply.length = Some(held.len());
    reply.body = Box::new(std::io::Cursor::new(held));
    Ok(reply)
}

/// Sends `response`. When the connection ends after it, because the client said so
/// (`Connection: close`, or HTTP/1.0 without keep-alive) or `close` (a body left unread), the
/// answer says `Connection: close` (#558, RFC 9112 §9.6). tiny_http closes such connections
/// but leaves that header out (it drops it from the headers it is given), and a client
/// pooling connections then sends its next request on the closed one, which fails: a POST
/// is not retried, so an update was lost.
fn respond<R: Read>(request: Request, response: Response<R>, close: bool) -> std::io::Result<()> {
    if !close && !client_closes(&request) {
        return request.respond(response);
    }
    let version = request.http_version().clone();
    let headers = request.headers().to_vec();
    let head = *request.method() == Method::Head;
    let mut writer = CloseHeader {
        inner: request.into_writer(),
        done: false,
    };
    response.raw_print(&mut writer, version, &headers, head, None)?;
    writer.flush()
}

/// Whether tiny_http closes the connection after answering `request`: as it decides.
fn client_closes(request: &Request) -> bool {
    let old = *request.http_version() == tiny_http::HTTPVersion(1, 0);
    match request_header(request, "Connection").map(str::to_ascii_lowercase) {
        Some(v) if v.contains("close") => true,
        Some(v) => old && !v.contains("keep-alive"),
        None => old,
    }
}

/// A writer that adds `Connection: close` after the status line of the response written
/// through it.
struct CloseHeader<W> {
    inner: W,
    done: bool,
}

impl<W: std::io::Write> std::io::Write for CloseHeader<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.done {
            return self.inner.write(buf);
        }
        match buf.iter().position(|&b| b == b'\n') {
            // No end of the status line here: what is written holds none either.
            None => self.inner.write(buf),
            Some(i) => {
                self.inner.write_all(&buf[..=i])?;
                self.inner.write_all(b"Connection: close\r\n")?;
                self.done = true;
                Ok(i + 1)
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Whether `path` is of OGC API features (`/{ds}/ogc/collections/{c}/items…`), whose `OPTIONS`
/// lists the methods the caller may use (#1087).
fn ogc_options(path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    matches!(segments.as_slice(), [ds, "ogc", "collections", _, "items", ..] if *ds != "$")
}

/// `OPTIONS` (`Allow`) and the Part 4 writes of OGC API Features (#1087): `POST` on the items,
/// `PUT`, `PATCH` and `DELETE` on a feature. They are REST writes ([`ogc::write`]).
fn ogc_write(
    state: &Arc<State>,
    request: &mut Request,
    context: &mut Context,
    entry: &Arc<Entry>,
    segments: &[&str],
    params: &Params,
    read_only: bool,
) -> Result<Reply, HttpError> {
    let method = request.method().clone();
    let base = format!("{}/{}/ogc", public_origin(state, request), segments[0]);
    let view = View::of(context);
    if method == Method::Options {
        context.operation = Some(Operation::Read);
        let writes = ogc_writes(state, request, context, read_only);
        let allow = ogc::allow(state, entry, &segments[2..], &view, writes)?;
        let mut reply = Reply::empty(204);
        reply.content_type = None;
        // For a form that makes a feature, so not for a browser's preflight. Finding it can take
        // reading the class's geometries: when that does not end in time, the header is left out.
        if allow.contains("POST")
            && request_header(request, "Access-Control-Request-Method").is_none()
        {
            let timeout = context.limits.timeout(None);
            if let Ok(Some(crs)) =
                ogc::new_feature_crs(state, entry, &segments[2..], timeout, &view)
            {
                reply.headers.push(crs);
            }
        }
        reply.headers.push(("Allow", allow));
        return Ok(reply);
    }
    let write = match method {
        Method::Post => rest::WriteMethod::Create,
        Method::Put => rest::WriteMethod::Replace,
        Method::Patch => rest::WriteMethod::Change,
        Method::Delete => rest::WriteMethod::Delete,
        _ => return Err(HttpError(405, format!("{method} is not allowed here"))),
    };
    context.operation = Some(Operation::Update);
    if read_only {
        return Err(HttpError(405, "The dataset is read-only".to_owned()));
    }
    if write == rest::WriteMethod::Delete {
        may_write_as(state, request, context)?;
    } else {
        may_write(state, request, context)?;
    }
    let timeout = context
        .limits
        .timeout(params.get("timeout").map(parse_timeout).transpose()?);
    let body = read_bytes(request, state.options.max_body)?;
    let options = tripletrail::UpdateOptions {
        base_iri: None,
        using: None,
        readable: context.readable.clone(),
        writable: context.writable.clone(),
        deletable: context.deletable.clone(),
        row_rules: context.row_rules.clone(),
        substitutions: Vec::new(),
        substitute_in_sub_selects: false,
    };
    ogc::write(
        state,
        entry,
        &segments[2..],
        params,
        &base,
        timeout,
        &view,
        &ogc::Edit {
            method: write,
            body: &body,
            options: &options,
            if_match: request_header(request, "If-Match"),
            content_crs: request_header(request, "Content-Crs"),
        },
    )
}

/// The OGC API's Part 4 writes (#1087) the caller may use: the `OPTIONS` that lists them, the
/// OpenAPI definition that describes them (#1429) and the conformance classes (#2199) ask alike.
fn ogc_writes(state: &State, request: &Request, context: &Context, read_only: bool) -> ogc::Writes {
    // Every graph (`None`), or one at least.
    let some = |graphs: &Option<tripletrail::ReadableGraphs>| {
        graphs
            .as_ref()
            .is_none_or(|g| g.default_graph || !g.named.is_empty())
    };
    if read_only
        || context.row_rules.is_some()
        || !some(&context.writable)
        || may_write_as(state, request, context).is_err()
    {
        ogc::Writes::None
    } else if some(&context.deletable) {
        ogc::Writes::All
    } else {
        ogc::Writes::Add
    }
}

/// Whether `url` is under a dataset's OGC API (`/{ds}/ogc`) or REST API (`/{ds}/api`), whose
/// 4xx answers are `application/problem+json` (#659). `/repositories/api` is not one: the RDF4J
/// API of a dataset called `api` (#2290), unless a dataset is called `repositories`.
fn answers_problems(url: &str, is_dataset: impl Fn(&str) -> bool) -> bool {
    let path = url.split_once('?').map_or(url, |(p, _)| p);
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    matches!(segments.as_slice(), [ds, "ogc" | "api", ..] if *ds != "$")
        && rdf4j::matches(&segments, is_dataset).is_none()
}

/// An error as `application/problem+json` (RFC 9457): `type`, `title`, `status`, `detail`.
pub(crate) fn problem_reply(status: u16, detail: &str) -> Reply {
    let title = tiny_http::StatusCode(status).default_reason_phrase();
    Reply::bytes(
        status,
        "application/problem+json",
        serde_json::json!({
            "type": "about:blank",
            "title": title,
            "status": status,
            "detail": detail,
        })
        .to_string()
        .into_bytes(),
    )
}

/// The dataset a request to `url` may read, as [`route`] resolves it: the name its first
/// path segment gives, and whether the only dataset is meant when no dataset has that name
/// (`/{service}`). None for what reads no dataset (`/$/…`, the root).
fn request_dataset(url: &str) -> Option<(&str, bool)> {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let first = segments.first().copied().unwrap_or("");
    if first.is_empty() || first == "$" || first == "~" {
        return None;
    }
    Some((
        first,
        segments.len() == 1 && routes::DATASET_SERVICES.contains(&first),
    ))
}

/// The read of the dataset a request reads, that an online compaction waits for (see
/// [`tripletrail::store::Store::reading`]). Other requests (`/$/…`, the web UI's files,
/// health probes) hold none, so they never wait for a compaction.
fn request_reading(state: &State, url: &str) -> Option<tripletrail::store::Reading> {
    let (name, single) = request_dataset(url)?;
    let registry = state.registry.read_unpoisoned();
    let entry = match registry.resolve(name) {
        Some(entry) => entry,
        None if single => registry.single()?,
        None => return None,
    };
    drop(registry);
    match entry.engine.store() {
        tripletrail::store::Dataset::TripleTrail(store) => Some(store.reading()),
        tripletrail::store::Dataset::Oxigraph(_) => None,
    }
}

fn handle(state: &Arc<State>, mut request: Request) {
    // With TLS, the HTTP server listens on loopback for the relay only. A connection the relay
    // has not registered (opened from this machine directly, or one whose client is no longer
    // known) is refused rather than answered as a loopback caller.
    #[cfg(feature = "tls")]
    if let Some(tls) = &state.tls
        && !request
            .remote_addr()
            .is_some_and(|r| tls.client_of(*r).is_some())
    {
        let _ = respond(
            request,
            tiny_http::Response::from_string("Use HTTPS on the server's address")
                .with_status_code(400),
            true,
        );
        return;
    }
    let _running = InFlight::new(&state.in_flight);
    let started = Instant::now();
    // Its queries stop when its client goes away (ent#251), until the answer is sent.
    let (stop, _) = stop::Stop::new(None);
    let _watch = (!answered_at_once(&request))
        .then(|| stop::watch(request.socket_fd(), &stop))
        .flatten();
    let _answering = stop::enter(Some(Arc::clone(&stop)));
    let mut context = Context::default();
    // Of the request this worker answered before.
    tripletrail::store::entail::limit_writes(None);
    // A trace left on this worker (by a panic between `enter` and `take`) is never another
    // request's.
    #[cfg(feature = "otel")]
    drop(otel::Trace::take());
    #[cfg(feature = "otel")]
    if let Some(tracer) = &state.tracer
        && let Some(trace) = otel::Trace::start(
            request_header(&request, "traceparent"),
            tracer.options.sample,
        )
    {
        trace.enter();
    }
    // OGC API and REST errors are JSON for the clients of those APIs (#659).
    let problem_json = answers_problems(request.url(), |name| {
        let registry = state.registry.read_unpoisoned();
        registry.resolve(name).is_some() || registry.opening(name).is_some()
    });
    // Held until the answer is written: a compaction does not replace the data of the
    // dataset this request reads while it reads ids of it (#760).
    let _reading = request_reading(state, request.url());
    // A panic while answering (a bug, e.g. in a geometry function) becomes a 500 for this
    // request instead of taking the worker thread down with it.
    let mut answer = || {
        panic::catch_unwind(AssertUnwindSafe(|| {
            // The write grant is the request's (DR 0020): none is left from another.
            tripletrail::store::grant::clear();
            let routed = route(state, &mut request, &mut context);
            tripletrail::store::grant::clear();
            routed
        }))
        .unwrap_or_else(|payload| Err(HttpError(500, panic_message(&*payload))))
    };
    // The audit log says what each change did to each graph (#207).
    #[cfg(feature = "enterprise")]
    let routed = if state.audit.is_some() {
        let (routed, graphs) = tripletrail::counting_changes(answer);
        context.graph_changes = graphs;
        routed
    } else {
        answer()
    };
    #[cfg(not(feature = "enterprise"))]
    let routed = answer();
    #[cfg(feature = "otel")]
    {
        context.trace = otel::Trace::take();
    }
    // `OPTIONS` on OGC API features that cannot say more (a CORS preflight, which carries no
    // credentials) offers the reads (#1087).
    let routed = match routed {
        Err(_)
            if *request.method() == tiny_http::Method::Options
                && ogc_options(request.url().split('?').next().unwrap_or_default()) =>
        {
            let mut reply = Reply::empty(204);
            reply.content_type = None;
            reply
                .headers
                .push(("Allow", "GET, HEAD, OPTIONS".to_owned()));
            Ok(reply)
        }
        routed => routed,
    };
    let routed = routed.and_then(|reply| with_length(&request, reply));
    // What a query stopped with its request failed with is the request's end, not a timeout.
    let routed = routed.map_err(|e| stop.error().unwrap_or(e));
    let reply = routed.unwrap_or_else(|HttpError(status, message)| {
        let (status, message) = disk_full(status, message);
        context.trip = metrics::Trip::of_error(status, &message);
        // The map's queries were all busy (#1544), a dataset is still being opened (#1580), or
        // the full-text index is being built: a turn comes soon.
        let busy = status == 503
            && (message == ogc::QUERIES_BUSY
                || message == import::FILES_BUSY
                || message.starts_with("SERVICE <")
                || message.ends_with(admin::BEING_OPENED)
                || message == tripletrail::Error::IndexBuilding.to_string());
        let mut reply = if problem_json && (400..500).contains(&status) {
            problem_reply(status, &message)
        } else {
            Reply::bytes(status, "text/plain; charset=utf-8", message.into_bytes())
        };
        if status == 401 {
            reply.headers.push((
                "WWW-Authenticate",
                "Bearer realm=\"tripletrail\"".to_owned(),
            ));
            // With password users, clients and browsers are asked for them too, as Fuseki
            // asks (#825).
            if state.auth.as_ref().is_some_and(|a| a.has_users()) {
                reply.headers.push((
                    "WWW-Authenticate",
                    "Basic realm=\"tripletrail\", charset=\"UTF-8\"".to_owned(),
                ));
            }
        }
        if status == 429 {
            let wait = context.retry_after.unwrap_or(1);
            reply.headers.push(("Retry-After", wait.to_string()));
        }
        if busy {
            reply.headers.push(("Retry-After", "1".to_owned()));
        }
        if context.vary_accept {
            reply.headers.push(("Vary", "Accept".to_owned()));
        }
        reply
    });
    let status = reply.status;
    let mut headers = Vec::new();
    #[cfg(feature = "replication")]
    let mut sync = None;
    // The lease this server holds on the dataset written, if any (#778): the write is
    // acknowledged only before its deadline.
    #[cfg(feature = "replication")]
    let mut lease = None;
    // After a write, where the dataset's log stands: a client reading from a replica next
    // sends it back as `TripleTrail-Min-Version` to see its own write (#217).
    if status < 300
        && matches!(
            context.operation,
            Some(Operation::Update | Operation::Upload)
        )
        && let Some(entry) = &context.dataset
        && let tripletrail::store::Dataset::TripleTrail(store) = entry.engine.store()
        && let Some(p) = store.log_position()
    {
        headers.extend(header(
            "TripleTrail-Version",
            &format!("{}:{}:{}", p.timeline, p.generation, p.length),
        ));
        // Followers waiting for a commit read the log again at once.
        #[cfg(feature = "replication")]
        state.acks.note_commit();
        #[cfg(feature = "replication")]
        {
            lease = replication::lease(state, &entry.name);
        }
        // With --sync-replicas, the write answers once that many replicas hold it (below).
        #[cfg(feature = "replication")]
        if state.options.sync_replicas > 0 {
            sync = Some((
                entry.name.clone(),
                (p.timeline.clone(), p.generation, p.length),
            ));
        }
    }
    // The wait runs on a thread of its own, so that the worker is free for the replicas'
    // reads of the log that bring the news (#764); past MAX_SYNC_WAITERS, on the worker.
    #[cfg(feature = "replication")]
    if let Some((name, (timeline, generation, length))) = sync {
        // A write's answer is short: read now, so the job can move to another thread.
        let mut body = Vec::new();
        let mut reply = reply;
        let _ = reply.body.read_to_end(&mut body);
        let (content_type, extra) = (reply.content_type, reply.headers);
        let waiting = Arc::clone(state);
        let job = move || {
            let reply = Reply {
                content_type,
                headers: extra,
                ..Reply::bytes(status, "", body)
            };
            let _running = InFlight::new(&waiting.in_flight);
            // Until the replicas hold it, --sync-timeout passes, or the lease's deadline
            // (renewed meanwhile) passes: a write is never acknowledged after it.
            // Under --failover a write is never acknowledged without its replicas (#779).
            let strict = waiting.failover.lock_unpoisoned().contains_key(&name);
            let held = waiting.acks.wait(
                &name,
                (&timeline, generation, length),
                waiting.options.sync_replicas,
                waiting.options.sync_timeout,
                lease.as_deref(),
                strict,
            );
            let mut headers = headers;
            headers.extend(header("TripleTrail-Replicas", &held.to_string()));
            let reply = replication::unless_lease_lost(lease.as_deref(), &name, reply);
            let reply = if strict && held < waiting.options.sync_replicas {
                replication::too_few_replicas(&name, held, waiting.options.sync_replicas)
            } else {
                reply
            };
            send_reply(&waiting, request, reply, headers, context, started);
        };
        if state.sync_waiters.fetch_add(1, Ordering::SeqCst) < MAX_SYNC_WAITERS {
            let counted = Arc::clone(state);
            let spawned = thread::Builder::new()
                .name("sync-write".into())
                .spawn(move || {
                    job();
                    counted.sync_waiters.fetch_sub(1, Ordering::SeqCst);
                });
            if spawned.is_err() {
                // The answer is lost with the thread (the client sees the connection close).
                state.sync_waiters.fetch_sub(1, Ordering::SeqCst);
            }
        } else {
            state.sync_waiters.fetch_sub(1, Ordering::SeqCst);
            job();
        }
        return;
    }
    #[cfg(feature = "replication")]
    let reply = match (&lease, &context.dataset) {
        (Some(l), Some(entry)) => replication::unless_lease_lost(Some(l), &entry.name, reply),
        _ => reply,
    };
    send_reply(state, request, reply, headers, context, started);
}

/// Writes deferred to threads of their own while they wait for --sync-replicas, at most.
#[cfg(feature = "replication")]
const MAX_SYNC_WAITERS: usize = 1024;

/// The `Server` header of every answer.
const SERVER: &str = concat!("TripleTrail/", env!("CARGO_PKG_VERSION"));

/// The `Content-Security-Policy` of an HTML answer whose handler sets none: the describe,
/// Linked Data and OGC pages and the like, built from data (#404). Script only from the server
/// itself and never inline, so an escaping slip in data-driven HTML runs nothing; styles
/// inline (the pages' own `<style>` and drawn bars); images from anywhere (pictures the data
/// links to); the describe map's tiles from the `--map-tiles` host; MapLibre's workers from
/// `blob:`.
/// An origin for `--frame-ancestors` (#47), as a CSP source: `http(s)://host[:port]`, nothing
/// after it but an optional `/`. The host may start with `*.` for its subdomains.
pub fn frame_ancestor(origin: &str) -> Result<String, String> {
    let o = origin.trim().trim_end_matches('/');
    let bad = || {
        format!(
            "--frame-ancestors takes origins such as https://intranet.example.org, not {origin:?}"
        )
    };
    let (scheme, host) = o.split_once("://").ok_or_else(bad)?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return Err(bad());
    }
    let name = host.strip_prefix("*.").unwrap_or(host);
    let (name, port) = match name.rsplit_once(':') {
        Some((n, p)) if !n.contains('[') || n.ends_with(']') => (n, Some(p)),
        _ => (name, None),
    };
    let name_ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '[' | ']' | ':'))
        && !name.starts_with('.')
        && !name.ends_with('.');
    let port_ok =
        port.is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.chars().all(|c| c.is_ascii_digit()));
    if !name_ok || !port_ok {
        return Err(bad());
    }
    Ok(format!("{scheme}://{}", host.to_ascii_lowercase()))
}

/// `frame-ancestors` of the pages other sites may frame (#47): this server, and the origins of
/// `--frame-ancestors`.
pub(crate) fn frame_ancestors(options: &Options) -> String {
    let mut s = "frame-ancestors 'self'".to_owned();
    for o in &options.frame_ancestors {
        s.push(' ');
        s.push_str(o);
    }
    s
}

pub(crate) fn data_page_csp(options: &Options) -> String {
    let tiles = options
        .map_tiles
        .as_deref()
        .and_then(tile_origin)
        .map(|o| format!(" {o}"))
        .unwrap_or_default();
    format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
         img-src * data: blob:; connect-src 'self'{tiles}; worker-src 'self' blob:; \
         object-src 'none'; {ancestors}; base-uri 'self'; form-action 'self'",
        ancestors = frame_ancestors(options)
    )
}

/// The origin of an XYZ tile URL template for a CSP source (`https://*.tile.example.org` for
/// `https://{s}.tile.example.org/{z}/{x}/{y}.png`), or None when it has no usable host.
fn tile_origin(template: &str) -> Option<String> {
    let (scheme, rest) = template.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next()?;
    let host: Vec<String> = host
        .split('.')
        .map(|label| {
            if label.contains('{') {
                "*".to_owned()
            } else {
                label.to_owned()
            }
        })
        .collect();
    let host = host.join(".");
    // A wildcard only as the first label, and nothing a CSP would read as another source.
    let ok = !host.is_empty()
        && !host[1..].contains('*')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '*' | '[' | ']'));
    ok.then(|| format!("{scheme}://{host}"))
}

/// Headers every answer gets unless its handler set its own (#404): `nosniff` on all, and
/// on HTML the data pages' CSP and `Referrer-Policy: strict-origin-when-cross-origin` (#1091:
/// other sites get only the origin, which tile servers such as OpenStreetMap's require).
fn security_headers(options: &Options, reply: &mut Reply) {
    let has = |reply: &Reply, name: &str| {
        reply
            .headers
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case(name))
    };
    if !has(reply, "X-Content-Type-Options") {
        reply
            .headers
            .push(("X-Content-Type-Options", "nosniff".to_owned()));
    }
    let html = reply.content_type.as_deref().is_some_and(|t| {
        let t = t.trim_start().to_ascii_lowercase();
        t.starts_with("text/html") || t.starts_with("application/xhtml+xml")
    });
    if !html {
        return;
    }
    if !has(reply, "Content-Security-Policy") {
        reply
            .headers
            .push(("Content-Security-Policy", data_page_csp(options)));
    }
    if !has(reply, "Referrer-Policy") {
        reply.headers.push((
            "Referrer-Policy",
            "strict-origin-when-cross-origin".to_owned(),
        ));
    }
}

/// Behind a reverse proxy under a path (`--base-path`, #588): puts `base` in front of a
/// `Location` that starts at the root, of the root paths a `Link` header names, and of the
/// root paths in an HTML page's attributes
/// (`href="/…"`, `src="/…"`, `action="/…"`, `data-…="/…"`), and has the page load
/// `/$/ui/base.js` first, which does the same for the paths its scripts ask for.
fn under_base_path(base: &str, reply: &mut Reply) {
    if base.is_empty() {
        return;
    }
    for (name, value) in &mut reply.headers {
        if name.eq_ignore_ascii_case("Location") && rooted(value) {
            value.insert_str(0, base);
        } else if name.eq_ignore_ascii_case("Link") {
            // `</kg/describe?…>; rel="alternate"`: each target that starts at the root.
            let mut targets = value.split('<');
            let mut out = targets.next().unwrap_or_default().to_owned();
            for target in targets {
                out.push('<');
                if rooted(target) {
                    out.push_str(base);
                }
                out.push_str(target);
            }
            *value = out;
        }
    }
    let html = reply.content_type.as_deref().is_some_and(|t| {
        let t = t.trim_start().to_ascii_lowercase();
        t.starts_with("text/html") || t.starts_with("application/xhtml+xml")
    });
    let encoded = reply
        .headers
        .iter()
        .any(|(n, _)| n.eq_ignore_ascii_case("Content-Encoding"));
    if !html || encoded {
        return;
    }
    let mut bytes = Vec::new();
    if reply.body.read_to_end(&mut bytes).is_err() {
        // What was read goes out as it is; the client sees the same cut it would have seen.
        reply.length = Some(bytes.len());
        reply.body = Box::new(std::io::Cursor::new(bytes));
        return;
    }
    let bytes = match String::from_utf8(bytes) {
        Ok(text) => under_base_path_html(base, &text).into_bytes(),
        Err(e) => e.into_bytes(),
    };
    reply.length = Some(bytes.len());
    reply.body = Box::new(std::io::Cursor::new(bytes));
}

/// A path from the server's root (`/x`), not a network-path reference (`//host/x`).
fn rooted(path: &str) -> bool {
    path.starts_with('/') && !path.starts_with("//")
}

/// [`under_base_path`] for the text of an HTML page.
fn under_base_path_html(base: &str, html: &str) -> String {
    let mut out = String::with_capacity(html.len() + 64 * base.len());
    let mut rest = html;
    while let Some(i) = rest.find(['"', '\'']) {
        let (before, after) = rest.split_at(i + 1);
        out.push_str(before);
        // An attribute's value: `=` before the quote, perhaps with spaces between.
        if before[..i].trim_end().ends_with('=') && rooted(after) {
            out.push_str(base);
        }
        rest = after;
    }
    out.push_str(rest);
    // The tools app loads its own (`/~/base.js`, #1335): it asks for nothing under `/$/`.
    if out.contains(&format!("\"{base}/~/base.js\"")) {
        return out;
    }
    let script = format!("<script src=\"{base}/$/ui/base.js\"></script>");
    match head_end(&out) {
        Some(at) => out.insert_str(at, &script),
        None => out.insert_str(0, &script),
    }
    out
}

/// Where the content of the page's `<head>` starts: just after its start tag.
fn head_end(html: &str) -> Option<usize> {
    let lower = html.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find("<head") {
        let at = from + i + "<head".len();
        if matches!(
            lower.as_bytes().get(at),
            Some(b'>' | b' ' | b'\t' | b'\n' | b'\r')
        ) {
            return lower[at..].find('>').map(|j| at + j + 1);
        }
        from = at;
    }
    None
}

/// Sends `reply` (with `headers`), then records and logs the request.
fn send_reply(
    state: &Arc<State>,
    mut request: Request,
    reply: Reply,
    mut headers: Vec<tiny_http::Header>,
    #[cfg_attr(not(feature = "otel"), allow(unused_mut))] mut context: Context,
    started: Instant,
) {
    let mut reply = reply;
    security_headers(&state.options, &mut reply);
    under_base_path(&state.options.base_path, &mut reply);
    let status = reply.status;
    // A result cut at max-rows with partial=true (#189).
    let cut = reply
        .headers
        .iter()
        .any(|(name, _)| *name == "X-Result-Incomplete");
    let close = !finish_expected_body(&mut request) || status == 408;
    if let Some(t) = &reply.content_type {
        // Turtle and N3 are UTF-8, and HTTP clients that know the old default of `text/*` take
        // them for Latin-1 unless told (#2055). As Fuseki does.
        let t = match t.as_str() {
            "text/turtle" => "text/turtle; charset=utf-8",
            "text/n3" => "text/n3; charset=utf-8",
            t => t,
        };
        headers.extend(header("Content-Type", t));
    }
    for (name, value) in &reply.headers {
        headers.extend(header(name, value));
    }
    // Names the engine, where tiny_http would say "tiny-http (Rust)": MatGUI's Explain view
    // recognises TripleTrail by it, and asks /{ds}/explain for the plan.
    headers.extend(header(
        "Server",
        if state.options.hide_version {
            "TripleTrail"
        } else {
            SERVER
        },
    ));
    let origin = if state.options.cors {
        Some("*")
    } else {
        request_header(&request, "Origin").filter(|o| {
            state
                .options
                .cors_origins
                .iter()
                .any(|allowed| allowed == o)
        })
    };
    if !state.options.cors && !state.options.cors_origins.is_empty() {
        headers.extend(header("Vary", "Origin"));
    }
    if let Some(origin) = origin {
        headers.extend(header("Access-Control-Allow-Origin", origin));
        // Headers a page on that origin may read (#223: the JavaScript client's `incomplete`).
        headers.extend(header(
            "Access-Control-Expose-Headers",
            "X-Result-Incomplete, X-Cache, X-Truncated, Server, TripleTrail-Violations, \
             TripleTrail-Tile-Version, TripleTrail-Added, TripleTrail-Removed, \
             TripleTrail-Ignored, TripleTrail-Warning, TripleTrail-Version, \
             TripleTrail-Replicas, ETag, Location, Content-Crs, TripleTrail-Stored-Crs",
        ));
        if *request.method() == Method::Options {
            headers.extend(header(
                "Access-Control-Allow-Methods",
                "GET, HEAD, POST, PUT, PATCH, DELETE, OPTIONS",
            ));
            headers.extend(header(
                "Access-Control-Allow-Headers",
                "Authorization, Content-Type, Content-Encoding, Accept, X-API-Key, If-Match, \
                 Content-Crs, X-TripleTrail-Client, TripleTrail-Min-Version",
            ));
        }
    }
    let head = *request.method() == Method::Head;
    #[cfg(feature = "enterprise")]
    let client = client_address(state, &request);
    #[cfg(feature = "enterprise")]
    let bytes_in = request_header(&request, "Content-Length").and_then(|n| n.parse::<u64>().ok());
    let method = request.method().to_string();
    let url = request.url().to_owned();
    let body: Body = if head {
        Box::new(std::io::empty())
    } else {
        reply.body
    };
    // The caller's turn and the turn on the dataset end once the body is read to its end,
    // before its last bytes are written: a client that sends its next request as soon as this
    // answer is in must not wait for, or be refused for, a turn this one still holds, nor see
    // it still running in the statistics.
    let length = if head { Some(0) } else { reply.length };
    if length == Some(0) {
        context.caller_permit = None;
        context.permit = None;
    }
    let body: Body = match (context.caller_permit.take(), context.permit.take()) {
        (None, None) => body,
        (permit, turn) => Box::new(ReleaseAtEnd {
            body,
            left: length,
            permit,
            turn,
        }),
    };
    let response = Response::new(StatusCode(status), headers, body, length, None);
    // Returns once the body is sent: the dataset is held until then.
    #[cfg(feature = "otel")]
    let sending = SystemTime::now();
    // Written before the answer goes out: a client that sees a change done finds it in the
    // log.
    #[cfg(feature = "enterprise")]
    if let Some(log) = &state.audit {
        let elapsed = started.elapsed();
        audit::record(
            log,
            state.options.audit_reads,
            &method,
            &url,
            status,
            elapsed,
            &context,
            client,
            request_header(&request, "X-TripleTrail-Client"),
            bytes_in,
        );
    }
    let sent = respond(request, response, close);
    let elapsed = started.elapsed();
    #[cfg(feature = "otel")]
    if let (Some(tracer), Some(mut trace)) = (&state.tracer, context.trace.take()) {
        // Streamed answers are evaluated while they are sent: this span holds the rest of
        // the evaluation too.
        trace.add(
            "http.send",
            sending,
            sent.as_ref().err().map(ToString::to_string),
        );
        tracer.send(request_spans(trace, &method, &url, status, &context));
    }
    #[cfg(not(feature = "otel"))]
    let _ = sent;
    if let Some(entry) = &context.dataset {
        entry.stats.record(context.operation, status);
        entry.timings.record(context.operation, status, elapsed);
        if let Some(trip) = context.trip.or(cut.then_some(metrics::Trip::Partial)) {
            entry.timings.trip(trip);
        }
    }
    if let (Some(limit), Some(text)) = (state.options.slow_query, &context.text)
        && elapsed >= limit
    {
        let line = serde_json::json!({
            "time": admin::rfc3339(SystemTime::now()),
            "event": "slow_query",
            "dataset": context.dataset.as_ref().map(|e| e.name.clone()),
            "operation": context.operation.map(|o| format!("{o:?}").to_lowercase()),
            "status": status,
            "ms": (elapsed.as_secs_f64() * 1e5).round() / 100.0,
            "query_hash": context.text_hash.map(|h| format!("{h:016x}")),
            "hints": context.hints.map(|h| h.to_string()),
            "text": text,
        });
        let mut err = std::io::stderr().lock();
        let _ = writeln!(err, "{line}");
    }
    // A slow map, OGC, REST, GraphQL or search request, with where its time went (#885).
    if let (Some(limit), Some(steps)) = (state.options.slow_query, &context.steps)
        && context.text.is_none()
        && elapsed >= limit
    {
        let (path, query) = url.split_once('?').unwrap_or((url.as_str(), ""));
        let line = serde_json::json!({
            "time": admin::rfc3339(SystemTime::now()),
            "event": "slow_request",
            "dataset": context.dataset.as_ref().map(|e| e.name.clone()),
            "method": method,
            "path": path,
            "params": slow_log::params(query),
            "status": status,
            "ms": (elapsed.as_secs_f64() * 1e5).round() / 100.0,
            "steps": steps.json(),
        });
        let mut err = std::io::stderr().lock();
        let _ = writeln!(err, "{line}");
    }
    if state.options.log_requests {
        let path = url.split_once('?').map_or(url.as_str(), |(p, _)| p);
        let mut line = serde_json::json!({
            "time": admin::rfc3339(SystemTime::now()),
            "method": method,
            "path": path,
            "status": status,
            "ms": (elapsed.as_secs_f64() * 1e5).round() / 100.0,
        });
        if let Some(entry) = &context.dataset {
            line["dataset"] = serde_json::json!(entry.name);
        }
        if let Some(h) = context.text_hash {
            line["query_hash"] = serde_json::json!(format!("{h:016x}"));
        }
        if let Some(h) = context.hints {
            line["hints"] = serde_json::json!(h.to_string());
        }
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}");
    }
}

/// The spans of a finished request: its own, named after its method and route, and its steps.
#[cfg(feature = "otel")]
fn request_spans(
    mut trace: otel::Trace,
    method: &str,
    url: &str,
    status: u16,
    context: &Context,
) -> Vec<otel::Span> {
    let path = url.split_once('?').map_or(url, |(p, _)| p);
    // A low-cardinality route: the dataset's name becomes `{dataset}`.
    let route = match &context.dataset {
        Some(entry) => {
            let prefix = format!("/{}", entry.name);
            match path.strip_prefix(&prefix) {
                Some(rest) if rest.is_empty() || rest.starts_with('/') => {
                    format!("/{{dataset}}{rest}")
                }
                _ => path.to_owned(),
            }
        }
        None if path.starts_with("/$/") => {
            // `/$/datasets/kg` → `/$/datasets`: admin routes keep their first segment.
            let mut parts = path.splitn(4, '/');
            [parts.next(), parts.next(), parts.next()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("/")
        }
        None => path.to_owned(),
    };
    trace.attributes.extend([
        ("http.request.method", otel::Attr::from(method)),
        ("url.path", otel::Attr::from(path)),
        ("http.route", otel::Attr::from(route.as_str())),
        (
            "http.response.status_code",
            otel::Attr::Int(i64::from(status)),
        ),
    ]);
    if let Some(entry) = &context.dataset {
        trace
            .attributes
            .push(("db.namespace", otel::Attr::from(entry.name.as_str())));
    }
    if let Some(o) = context.operation {
        trace.attributes.push((
            "db.operation.name",
            otel::Attr::from(format!("{o:?}").to_lowercase()),
        ));
    }
    if let Some(h) = context.text_hash {
        trace.attributes.push((
            "tripletrail.query_hash",
            otel::Attr::from(format!("{h:016x}")),
        ));
    }
    // Server errors only: a 4xx is the caller's (OpenTelemetry's HTTP conventions).
    let error = (status >= 500).then(|| format!("HTTP {status}"));
    trace.finish(format!("{method} {route}"), error)
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    let detail = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("unknown cause");
    format!("Internal error: {detail}")
}

/// A `timeout` parameter in seconds: a finite, non-negative number that fits a [`Duration`].
fn parse_timeout(value: &str) -> Result<Duration, HttpError> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .and_then(|t| Duration::try_from_secs_f64(t).ok())
        .ok_or_else(|| HttpError::bad_request(format!("Invalid timeout {value}")))
}

/// Query string and form parameters.
pub(crate) struct Params(pub(crate) Vec<(String, String)>);

impl Params {
    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn has(&self, name: &str) -> bool {
        self.0.iter().any(|(k, _)| k == name)
    }

    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.0
            .iter()
            .filter(move |(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// The IRIs of a repeatable parameter, or 400 for one that isn't an IRI.
fn iri_params(params: &Params, name: &str) -> Result<Vec<NamedNode>, HttpError> {
    params
        .all(name)
        .map(|v| {
            NamedNode::new(v)
                .map_err(|e| HttpError::bad_request(format!("{name}: <{v}> is not an IRI: {e}")))
        })
        .collect()
}

/// The `boundary` parameter of a multipart content type.
fn boundary(content_type: &str) -> Option<&str> {
    content_type.split(';').skip(1).find_map(|p| {
        let (name, value) = p.split_once('=')?;
        name.trim()
            .eq_ignore_ascii_case("boundary")
            .then(|| value.trim().trim_matches('"'))
    })
}

/// A part of an upload, with its RDF format when its Content-Type or file name says it.
type FormPart<'a> = (Option<rdf_formats::Format>, &'a [u8]);

/// The parts of a `multipart/form-data` body, with the RDF format of each: its own
/// Content-Type, or else the extension of its file name; `None` when neither says.
fn multipart<'a>(body: &'a [u8], boundary: &str) -> Result<Vec<FormPart<'a>>, HttpError> {
    let delimiter = format!("--{boundary}");
    let find = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).position(|w| w == needle);
    let bad = |what: &str| HttpError::bad_request(format!("multipart/form-data: {what}"));
    let mut rest = &body[find(body, delimiter.as_bytes()).ok_or_else(|| bad("no boundary"))?..];
    let mut parts = Vec::new();
    loop {
        rest = &rest[delimiter.len()..];
        if rest.starts_with(b"--") {
            return Ok(parts);
        }
        let start = find(rest, b"\r\n\r\n").ok_or_else(|| bad("a part without headers"))?;
        let headers = String::from_utf8_lossy(&rest[..start]);
        let content = &rest[start + 4..];
        let end = find(content, format!("\r\n{delimiter}").as_bytes())
            .ok_or_else(|| bad("no closing boundary"))?;
        let mut format = None;
        for line in headers.split("\r\n") {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            if name.trim().eq_ignore_ascii_case("content-type") {
                let media = value.split(';').next().unwrap_or_default().trim();
                format = format.or(rdf_formats::Format::from_media_type(media));
            } else if name.trim().eq_ignore_ascii_case("content-disposition") {
                let extension = value
                    .split(';')
                    .find_map(|p| p.trim().strip_prefix("filename="))
                    .and_then(|f| f.trim_matches('"').rsplit_once('.'))
                    .map(|(_, e)| e.to_owned());
                format = format.or(extension
                    .as_deref()
                    .and_then(rdf_formats::Format::from_extension));
            }
        }
        parts.push((format, &content[..end]));
        rest = &content[end + 2..];
    }
}

/// The `charset` parameter of a content type.
fn charset(content_type: &str) -> Option<&str> {
    content_type.split(';').skip(1).find_map(|p| {
        let (name, value) = p.split_once('=')?;
        name.trim()
            .eq_ignore_ascii_case("charset")
            .then(|| value.trim().trim_matches('"'))
    })
}

/// The languages of the request's `Accept-Language`, the most wanted first and separated by
/// commas (`nl-BE,nl,fr`), as [`tiles::label_rank`] reads them, if it names any (#2058).
pub(crate) fn languages(request: &Request) -> Option<String> {
    languages_of(request_header(request, "Accept-Language")?)
}

/// The languages one reader is served in at most: a header can hold any number.
const MAX_LANGUAGES: usize = 8;

fn languages_of(header: &str) -> Option<String> {
    let mut wanted: Vec<(f32, &str)> = header
        .split(',')
        .filter_map(|part| {
            let (tag, parameters) = part.split_once(';').unwrap_or((part, ""));
            let tag = tag.trim();
            let q = parameters
                .split(';')
                .find_map(|p| p.trim().strip_prefix(['q', 'Q'])?.trim().strip_prefix('='))
                .and_then(|q| q.trim().parse().ok())
                .unwrap_or(1.0);
            // `q=0`: not this one. `*`, any language, is what is left anyway.
            (tiles::is_language_tag(tag) && q > 0.0).then_some((q, tag))
        })
        .collect();
    // Stable: of two wanted as much, the first.
    wanted.sort_by(|a, b| b.0.total_cmp(&a.0));
    wanted.truncate(MAX_LANGUAGES);
    let tags: Vec<&str> = wanted.into_iter().map(|(_, tag)| tag).collect();
    (!tags.is_empty()).then(|| tags.join(","))
}

pub(crate) fn request_header<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request
        .headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str())
}

/// The media type of the body, without parameters, lower case.
pub(crate) fn content_type(request: &Request) -> Option<String> {
    request_header(request, "Content-Type").map(|t| {
        t.split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
    })
}

fn text_hash(text: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// The address of the connection's other end: the client, also for a request that came over
/// TLS (which reaches the HTTP server from the relay, on loopback).
pub(crate) fn remote_addr(state: &State, request: &Request) -> Option<SocketAddr> {
    let remote = *request.remote_addr()?;
    #[cfg(feature = "tls")]
    if let Some(tls) = &state.tls {
        // Never the relay's own loopback address (`handle` refuses those requests).
        return tls.client_of(remote);
    }
    #[cfg(not(feature = "tls"))]
    let _ = state;
    Some(remote)
}

/// Whether the request came over TLS to this server (not through a proxy).
fn is_https(state: &State, request: &Request) -> bool {
    #[cfg(feature = "tls")]
    if let (Some(tls), Some(remote)) = (&state.tls, request.remote_addr()) {
        return tls.client_of(*remote).is_some();
    }
    let _ = (state, request);
    false
}

/// The client's address: behind a trusted proxy of the auth configuration, the address it
/// forwarded for.
pub(crate) fn client_address(state: &State, request: &Request) -> Option<std::net::IpAddr> {
    let remote = remote_addr(state, request).map(|a| a.ip());
    match &state.auth {
        Some(auth) => auth.client(
            &|name| {
                request
                    .headers()
                    .iter()
                    .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
                    .map(|h| h.value.as_str().to_owned())
            },
            remote,
        ),
        None => remote,
    }
}

/// Makes `entry` the request's dataset, once it has a turn under the dataset's limits.
pub(crate) fn use_dataset(
    state: &State,
    context: &mut Context,
    entry: &Arc<Entry>,
) -> Result<(), HttpError> {
    let limits = limits::Limits::of(state, &entry.name);
    // Set first, so a refusal counts in the dataset's statistics.
    context.dataset = Some(Arc::clone(entry));
    // What a write leads to in a kept entailment takes no longer than a query may.
    tripletrail::store::entail::limit_writes(limits.timeout(None));
    context.limits = limits;
    // The store checks every commit of this request against the caller's grants too
    // (DR 0020), whatever route wrote it.
    if let Some(grant) = &context.write_grant
        && let Some(store) = entry.engine.store_id()
    {
        let set = |g: &tripletrail::ReadableGraphs| tripletrail::store::grant::GraphSet {
            default_graph: g.default_graph,
            named: g.named.clone(),
        };
        tripletrail::store::grant::set(tripletrail::store::grant::WriteGrant {
            store,
            insert: grant.insert.as_ref().map(set),
            remove: grant.remove.as_ref().map(set),
            strict: !state.options.unchecked_route_writes,
        });
    }
    context.permit = Some(limits::enter(entry, &limits)?);
    // After taking its turn, so a wait counts under the dataset's maxConcurrent.
    #[cfg(feature = "replication")]
    if let Some(version) = &context.min_version {
        replication::await_version(state, &entry.name, version)?;
    }
    Ok(())
}

fn route(
    state: &Arc<State>,
    request: &mut Request,
    context: &mut Context,
) -> Result<Reply, HttpError> {
    browser::check_host(state, request)?;
    let url = request.url().to_owned();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let mut params = Params(
        form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect(),
    );
    context.min_version = request_header(request, "TripleTrail-Min-Version").map(str::to_owned);
    let method = request.method().clone();
    // `OPTIONS` on OGC API features says which methods this caller may use (#1087): it is
    // answered after the caller is known.
    if method == Method::Options && !ogc_options(path) {
        let mut reply = Reply::empty(204);
        reply.content_type = None;
        return Ok(reply);
    }
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    // The user guide holds no data: it needs no credentials, and no limit meant for the API.
    if let (Some(folder), ["$", "docs", rest @ ..]) = (&state.options.docs_dir, segments.as_slice())
        && matches!(method, Method::Get | Method::Head)
    {
        return docs_site::serve(folder, path, rest);
    }
    // Browser sign-in (#198) is how a browser gets credentials: it needs none.
    #[cfg(feature = "enterprise")]
    if let ["$", "sso", rest @ ..] = segments.as_slice() {
        return sso::route(state, request, rest, &params);
    }
    // The open edition has no browser sign-in: nothing to choose, rather than a 404 that every
    // page of the web UI, which asks, would log (#369).
    #[cfg(not(feature = "enterprise"))]
    if let ["$", "sso"] = segments.as_slice()
        && matches!(method, Method::Get | Method::Head)
    {
        return Ok(json_reply(
            200,
            &serde_json::json!({ "signIn": [], "signedIn": null }),
        ));
    }
    browser::cross_site_change(state, request, &method, &segments)?;
    if let ["$", "ready"] = segments.as_slice() {
        context.caller = caller_if_known(state, request);
    }
    if let Some(auth) = &state.auth
        && !matches!(
            segments.as_slice(),
            ["$", "ping" | "ready"]
                | ["$", "role", _]
                | ["$", "ui", "config.json"]
                | ["$", "ui", "brand", _]
        )
    {
        let remote = remote_addr(state, request).map(|a| a.ip());
        let header = |name: &str| {
            request
                .headers()
                .iter()
                .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
                .map(|h| h.value.as_str().to_owned())
        };
        let caller = match auth.identify(&header, remote) {
            Ok(caller) => caller,
            // A browser opening the web UI or the tools app without credentials signs in
            // (#198, enterprise#15), and comes back to the page it opened.
            #[cfg(feature = "enterprise")]
            Err(HttpError(401, _))
                if matches!(method, Method::Get)
                    && (matches!(segments.as_slice(), [] | ["$", "ui", ..])
                        || (state.options.tools && matches!(segments.as_slice(), ["~", ..])))
                    // The tools app's page after Sign out (enterprise#200) stays signed out
                    // until the reader chooses to sign in again.
                    && !(segments.as_slice() == ["~"] && params.has("signed-out"))
                    && request_header(request, "Accept")
                        .is_some_and(|a| a.contains("text/html"))
                    && auth.browser_sign_in().is_some() =>
            {
                let back: String = form_urlencoded::byte_serialize(url.as_bytes()).collect();
                let mut reply = Reply::empty(302);
                reply.content_type = None;
                reply
                    .headers
                    .push(("Location", format!("/$/sso/login?return={back}")));
                return Ok(reply);
            }
            // The tools app's pages, files and public config hold no data (#1335): without
            // credentials, or with ones that are not accepted, they answer as to a caller who
            // may read nothing. The config still says so when the server is refusing keys
            // for a while (429, too many unknown ones), so the sign-in dialog can tell a
            // throttled key from a refused one (#44).
            Err(e)
                if state.options.tools
                    && matches!(segments.as_slice(), ["~", ..])
                    && matches!(method, Method::Get | Method::Head)
                    && !(e.0 == 429 && segments.as_slice() == ["~", "config.json"]) =>
            {
                return ui::tools(state, request, &segments[1..], &method, None, false);
            }
            // So do the admin UI's own (#2062): the page asks for the key when the server
            // refuses it the list of datasets. `/` leads to them.
            Err(_)
                if state.options.ui
                    && matches!(segments.as_slice(), ["$", "ui", ..])
                    && matches!(method, Method::Get | Method::Head) =>
            {
                return ui::serve(state, request, &segments[2..], None);
            }
            Err(HttpError(401, _))
                if (state.options.ui || state.options.tools)
                    && segments.is_empty()
                    && params.0.is_empty()
                    && matches!(method, Method::Get | Method::Head)
                    && request_header(request, "Accept")
                        .is_some_and(|a| a.contains("text/html")) =>
            {
                let mut reply = Reply::empty(302);
                reply
                    .headers
                    .push(("Location", ui::home(&state.options).to_owned()));
                return Ok(reply);
            }
            Err(e) => return Err(e),
        };
        let real = header(auth::VIEW_AS).map(|_| caller.clone());
        let caller = auth::view_as(caller, &header)?;
        // The admin behind a view-as request (#207): the audit log names them, and the
        // access pages refuse changes made under another name.
        context.viewer = real;
        // A browser session may change things only from the server's own pages (#198): a
        // page of another site cannot use it to send changes (CSRF). Its cookie is also
        // `SameSite=Lax`.
        #[cfg(feature = "enterprise")]
        if caller.method == auth::Method::Session
            && !matches!(method, Method::Get | Method::Head)
            && !auth
                .browser_sign_in()
                .is_some_and(|s| sso::same_origin(&s, request))
        {
            return Err(HttpError(
                403,
                "A change made with a browser sign-in must come from this server's own pages \
                 (Origin)"
                    .to_owned(),
            ));
        }
        // Single sign-on needs a licence that covers it (#198): without, its tokens are
        // refused, and keys, passwords and trusted headers go on working.
        #[cfg(feature = "enterprise")]
        if !sign_in_licensed(state, &caller) {
            return Err(auth::unauthorized(
                "Single sign-on needs a TripleTrail Enterprise licence that covers sso",
            ));
        }
        context.caller = Some(caller);
    }
    context.hides_version = admin::hides_version(state, request, context.caller.as_ref());
    // Health checks are never limited, nor are the web UIs' own files: one page is some fifty of
    // them at once, which a limit meant for the API would leave half loaded (#1805).
    let unlimited = match segments.as_slice() {
        ["$", "ping" | "ready"] | ["$", "role", _] => true,
        ["$", "ui", ..] => matches!(method, Method::Get | Method::Head),
        ["~", ..] => state.options.tools && matches!(method, Method::Get | Method::Head),
        _ => false,
    };
    if !unlimited {
        let caller = context.caller.as_ref();
        match limits::admit_caller(
            state,
            caller.and_then(|c| c.agent.as_deref()),
            caller.map_or(&[][..], |c| &c.groups),
            client_address(state, request),
        ) {
            Ok(permit) => context.caller_permit = permit,
            Err(limits::Refused(error, wait)) => {
                context.retry_after = Some(wait);
                return Err(error);
            }
        }
    }
    {
        let registry = state.registry.read_unpoisoned();
        let rdf4j = rdf4j::matches(&segments, |name| {
            registry.resolve(name).is_some() || registry.opening(name).is_some()
        });
        drop(registry);
        if let Some(rest) = rdf4j {
            return rdf4j::route(state, request, rest, &mut params, context);
        }
    }
    // Every route is in `routes.rs`, which the leak suite reads (#402).
    use routes::{DATASET_SERVICES as SERVICES, DATASET_TREES};
    let (entry, service) = {
        let registry = state.registry.read_unpoisoned();
        match segments.as_slice() {
            ["$", "workspaces", rest @ ..] => {
                drop(registry);
                return workspace::route(state, request, rest, &mut params, context);
            }
            ["$", rest @ ..] => {
                drop(registry);
                return admin::route(state, request, rest, &mut params, context);
            }
            // The tools app (#1334), before the datasets and the Linked Data lookup: a
            // `--base-iri` that covers `/~/` loses these paths (the server warns at start).
            ["~", rest @ ..] if state.options.tools => {
                drop(registry);
                return ui::tools(state, request, rest, &method, context.caller.as_ref(), true);
            }
            [".well-known", "void"] => {
                // A dataset of which the caller reads only some graphs is described from
                // those (#203).
                let entries: Vec<(Arc<Entry>, Option<ReadableGraphs>)> = registry
                    .datasets
                    .values()
                    .filter_map(|e| {
                        let view = may_list(state, context.caller.as_ref(), &[e.name.as_str()])?;
                        Some((Arc::clone(e), view))
                    })
                    .collect();
                drop(registry);
                return describe_datasets(state, request, &params, &method, &entries);
            }
            [".well-known", "dcat"] => {
                if !matches!(method, Method::Get | Method::Head) {
                    return Err(HttpError(405, format!("{method} is not allowed here")));
                }
                let mut all: Vec<&str> = registry
                    .datasets
                    .values()
                    .map(|e| e.name.as_str())
                    .collect();
                all.sort_unstable();
                all.dedup();
                // Listed as in `/.well-known/void`.
                let listed: Vec<&str> = all
                    .iter()
                    .copied()
                    .filter(|name| may_list(state, context.caller.as_ref(), &[name]).is_some())
                    .collect();
                let format = rdf_format(request, &params, RdfFormat::Turtle, true)?;
                let origin = public_origin(state, request);
                let aliases: Vec<(&str, &str)> = registry
                    .aliases
                    .iter()
                    .map(|(alias, a)| (alias.as_str(), a.target.as_str()))
                    .collect();
                let triples = dcat::describe(
                    &origin,
                    &listed,
                    &all,
                    &aliases,
                    state.options.catalog.as_deref(),
                    state.options.branding.name.as_deref(),
                    state.options.branding.contact_email.as_deref(),
                )?;
                drop(registry);
                let body = service_description::serialize(&triples, format)?;
                return Ok(Reply::bytes(200, format.media_type(), body));
            }
            [] if (state.options.ui || state.options.tools)
                && params.0.is_empty()
                && matches!(method, Method::Get | Method::Head) =>
            {
                let mut reply = Reply::empty(302);
                reply
                    .headers
                    .push(("Location", ui::home(&state.options).to_owned()));
                return Ok(reply);
            }
            _ => {
                let named = segments.first().and_then(|ds| registry.resolve(ds));
                // `/{service}` on the only dataset, when the first segment names none.
                let single = match segments.as_slice() {
                    [service] if named.is_none() && SERVICES.contains(service) => registry.single(),
                    _ => None,
                };
                match (segments.as_slice(), named, single) {
                    ([_], Some(entry), _) => {
                        let graphs = asks_graph_store(request, &params);
                        (entry, if graphs { "data" } else { "sparql" })
                    }
                    ([_, tree, ..], Some(entry), _) if DATASET_TREES.contains(tree) => {
                        (entry, *tree)
                    }
                    // `/{ds}/sparql` takes queries only, as on Fuseki: it is `/{ds}/query`.
                    ([_, "sparql"], Some(entry), _) | (["sparql"], None, Some(entry)) => {
                        (entry, "query")
                    }
                    ([_, service], Some(entry), _) if SERVICES.contains(service) => {
                        (entry, *service)
                    }
                    ([service], None, Some(entry)) => (entry, *service),
                    _ => {
                        // The name asked for, and the dataset it will mean (#1580).
                        let named = |name: &str| {
                            let dataset = registry.opening(name)?;
                            Some((name.to_owned(), dataset.to_owned()))
                        };
                        let opening = match segments.as_slice() {
                            [service] if SERVICES.contains(service) => {
                                named(service).or_else(|| named(registry.single_opening()?))
                            }
                            [name] => named(name),
                            [name, tree, ..] if DATASET_TREES.contains(tree) => named(name),
                            [name, service] if SERVICES.contains(service) => named(name),
                            _ => None,
                        };
                        drop(registry);
                        if let Some((name, dataset)) = opening {
                            return Err(still_opening(state, context, &name, &dataset));
                        }
                        return dereference(state, request, &params, &method, path, context);
                    }
                }
            }
        }
    };
    let asked = segments.first().copied().unwrap_or_default();
    // `search/similar`, `search/results`, `search/values` and `search/sparql` read as a GET also
    // when their parameters come as a form.
    let reads = matches!(method, Method::Get | Method::Head)
        || (service == "ogc" && method == Method::Options)
        || (service == "search"
            && method == Method::Post
            && matches!(segments.get(2..), Some([w]) if matches!(*w, "similar" | "results" | "values" | "sparql")));
    // A caller that may read only some graphs gets the services that keep to them.
    let partial_ok = matches!(
        service,
        "query" | "sparql" | "update" | "patch" | "data" | "explain" | "why-empty" | "graphql"
            | "mcp" | "data-shape"
    )
        || (service == "void" && matches!(method, Method::Get | Method::Head))
        || (matches!(
            service,
            "get" | "describe" | "ogc" | "tiles" | "api" | "search" | "examples"
        ) && reads)
        // REST writes go through the engine, which checks each graph written (#201); so do
        // OGC API Features writes, which are REST writes (#1087).
        || service == "api"
        || service == "ogc";
    // Row rules apply to queries, explain, descriptions, Graph Store reads, OGC and tiles
    // (#202).
    let rows_ok = matches!(
        service,
        "query" | "sparql" | "explain" | "why-empty" | "update" | "patch" | "graphql" | "mcp"
    ) || service == "data"
        || (matches!(
            service,
            "describe" | "get" | "ogc" | "tiles" | "api" | "search"
        ) && reads);
    // The steps of the requests the slow query log lists them for (#885).
    if state.options.slow_query.is_some()
        && matches!(service, "tiles" | "ogc" | "api" | "graphql" | "search")
    {
        context.steps = Some(slow_log::Steps::new(state.options.slow_query_texts));
    }
    warm_row_rules(state, &entry);
    check_access(
        state,
        context,
        &[asked, entry.name.as_str()],
        partial_ok,
        rows_ok,
    )?;
    let engine = entry.engine.clone();
    let read_only = entry.mode == Mode::ReadOnly;
    use_dataset(state, context, &entry)?;
    // The dataset's query memory (#189); a SPARQL request may ask for less.
    let engine = with_query_memory(engine, &context.limits, None);
    let engine = &engine;

    match service {
        "describe" => {
            if !matches!(method, Method::Get | Method::Head) {
                return Err(HttpError(405, format!("{method} is not allowed here")));
            }
            context.operation = Some(Operation::Read);
            let iri = params
                .get("iri")
                .ok_or_else(|| HttpError::bad_request("Missing the iri parameter"))?;
            let iri = NamedNode::new(iri)
                .map_err(|e| HttpError::bad_request(format!("Invalid IRI {iri}: {e}")))?;
            let doc = linked_data::negotiate(request, &params)?;
            let entry = Arc::clone(&entry);
            let rows = row_view(engine, context)?;
            // `reader=forms`: the rows the record forms show (Records, #81), with the shapes'
            // `tts:hiddenFrom`/`tts:onlyFor` for forms in place of those for describe pages.
            let reader = match params.get("reader") {
                None | Some("describe") => tripletrail::shapes::Reader::Describe,
                Some("forms") => tripletrail::shapes::Reader::Forms,
                Some(other) => {
                    return Err(HttpError::bad_request(format!(
                        "Unknown reader {other}: describe or forms"
                    )));
                }
            };
            // With `preview=`, the shapes of a preview (`POST /{ds}/tiles/preview`) in place
            // of the dataset's own, kept in the links to other resources.
            let preview = params.get("preview");
            let files = preview
                .map(|id| tiles::preview_files(&entry, id))
                .transpose()?;
            // With `profile=`, the shapes of those profiles (#1367), kept in the links too.
            let _profile = shapes::ProfileScope::of(state, &entry, &params, &View::of(context))?;
            // After a write, the page answers from the profile kept from before it (#1539).
            let _kept = shapes::KeptProfile::scope();
            let profiles = shapes::asked_profiles(tripletrail::shapes::Reader::Describe);
            let describe_url = |iri: &str| {
                let mut query = form_urlencoded::Serializer::new(String::new());
                query.append_pair("iri", iri);
                if let Some(id) = preview {
                    query.append_pair("preview", id);
                }
                for p in &profiles {
                    query.append_pair("profile", p.as_str());
                }
                format!("{path}?{}", query.finish())
            };
            let href = |iri: &str| match preview {
                Some(_) => describe_url(iri),
                None if !profiles.is_empty() => describe_url(iri),
                None => local_href(state, iri).unwrap_or_else(|| describe_url(iri)),
            };
            let shapes = || match &files {
                Some(files) => {
                    shapes::projected_with(state, &entry, reader, &View::of(context), files)
                }
                None => shapes::projected(state, &entry, reader, &View::of(context)),
            };
            return linked_data::answer(
                request,
                &linked_data::Answer {
                    engine,
                    links: linked_data::Links::Query(describe_url(iri.as_str())),
                    iri,
                    doc,
                    attached: entry.attached,
                    href: &href,
                    readable: context.readable.as_ref(),
                    rows: rows.as_ref(),
                    shapes: &shapes,
                    ui: state.options.ui || state.options.tools,
                    tools: state.options.tools,
                    offered: state.options.tools_config.tools_of(&entry.name),
                    brand: &state.options.branding,
                    scripts: ui::page_scripts(&state.options),
                    dataset: &entry.name,
                    basemap: state.options.map_tiles.as_deref().map(|t| {
                        (
                            t,
                            state.options.map_attribution.as_deref().unwrap_or_default(),
                        )
                    }),
                },
            );
        }
        "api" => {
            let write = match method {
                Method::Get | Method::Head => None,
                Method::Post => Some(rest::WriteMethod::Create),
                Method::Put => Some(rest::WriteMethod::Replace),
                Method::Patch => Some(rest::WriteMethod::Change),
                Method::Delete => Some(rest::WriteMethod::Delete),
                _ => return Err(HttpError(405, format!("{method} is not allowed here"))),
            };
            let entry = Arc::clone(&entry);
            // With `preview=`, the shapes of a preview in place of the dataset's own; reads only.
            let _preview = match write {
                None => rest::PreviewScope::of(&entry, &params)?,
                Some(_) if params.get("preview").is_some() => {
                    return Err(HttpError::bad_request(
                        "A preview's shapes are read, not written with: leave out preview=",
                    ));
                }
                Some(_) => None,
            };
            let base = format!("{}/{}/api", public_origin(state, request), segments[0]);
            let timeout = context
                .limits
                .timeout(params.get("timeout").map(parse_timeout).transpose()?);
            let view = View::of(context).reading(languages(request));
            // Many records in one transaction (#1152), or the rows of a CSV file (#1155).
            if segments[2..] == ["batch"] || segments[2..] == ["import"] {
                let csv = segments[2] == "import";
                if write != Some(rest::WriteMethod::Create) {
                    let mut reply = Reply::bytes(
                        405,
                        "text/plain; charset=utf-8",
                        if csv {
                            b"POST a CSV import here".to_vec()
                        } else {
                            b"POST a batch of operations here".to_vec()
                        },
                    );
                    reply.headers.push(("Allow", "POST".to_owned()));
                    return Ok(reply);
                }
                context.operation = Some(Operation::Update);
                if read_only {
                    return Err(HttpError(405, "The dataset is read-only".to_owned()));
                }
                may_write_as(state, request, context)?;
                let body = read_bytes(request, state.options.max_body)?;
                let options = tripletrail::UpdateOptions {
                    base_iri: None,
                    using: None,
                    readable: context.readable.clone(),
                    writable: context.writable.clone(),
                    deletable: context.deletable.clone(),
                    row_rules: context.row_rules.clone(),
                    substitutions: Vec::new(),
                    substitute_in_sub_selects: false,
                };
                let write = if csv { rest::import } else { rest::batch };
                return write(
                    state,
                    &entry,
                    &params,
                    timeout,
                    &view,
                    &body,
                    &options,
                    &|| within_quota(context),
                );
            }
            if let Some(write) = write {
                context.operation = Some(Operation::Update);
                if read_only {
                    return Err(HttpError(405, "The dataset is read-only".to_owned()));
                }
                if write == rest::WriteMethod::Delete {
                    may_write_as(state, request, context)?;
                } else {
                    may_write(state, request, context)?;
                }
                let body = read_bytes(request, state.options.max_body)?;
                let options = tripletrail::UpdateOptions {
                    base_iri: None,
                    using: None,
                    readable: context.readable.clone(),
                    writable: context.writable.clone(),
                    deletable: context.deletable.clone(),
                    row_rules: context.row_rules.clone(),
                    substitutions: Vec::new(),
                    substitute_in_sub_selects: false,
                };
                return rest::write(
                    state,
                    &entry,
                    &segments[2..],
                    &params,
                    &base,
                    timeout,
                    &view,
                    &rest::WriteRequest {
                        method: write,
                        body: &body,
                        options: &options,
                        if_match: request_header(request, "If-Match"),
                        precondition: None,
                        geometry: None,
                    },
                );
            }
            context.operation = Some(Operation::Read);
            context.vary_accept = true;
            let accept = accepted(request);
            return rest::route(
                state,
                &entry,
                &segments[2..],
                &params,
                &base,
                timeout,
                &view,
                &accept,
                api_security::Security::of(state, &[asked, entry.name.as_str()]),
            );
        }
        "mcp" => {
            if !state.options.mcp {
                return Err(HttpError(
                    404,
                    "No MCP endpoint: start the server with --mcp".to_owned(),
                ));
            }
            // Streamable HTTP without a stream: nothing to GET.
            if method != Method::Post {
                let mut reply = Reply::bytes(
                    405,
                    "text/plain; charset=utf-8",
                    b"POST JSON-RPC messages here".to_vec(),
                );
                reply.headers.push(("Allow", "POST".to_owned()));
                return Ok(reply);
            }
            // A browser page reaches the endpoint only from an origin --cors allows: MCP asks
            // servers to check Origin, against DNS rebinding. Agents send none.
            if let Some(o) = request_header(request, "Origin")
                && !state.options.cors
                && !state
                    .options
                    .cors_origins
                    .iter()
                    .any(|allowed| allowed == o)
            {
                return Err(HttpError(
                    403,
                    format!("Origin {o} may not use the MCP endpoint: see --cors"),
                ));
            }
            context.operation = Some(Operation::Read);
            let body = read_bytes(request, state.options.max_body)?;
            let entry = Arc::clone(&entry);
            let call = mcp::Call {
                state,
                context,
                entry: &entry,
                asked,
                engine,
                origin: public_origin(state, request),
                ran: std::cell::RefCell::new(None),
            };
            let reply = mcp::answer(&call, &body);
            if let Some(text) = call.ran.into_inner() {
                context.operation = Some(Operation::Query);
                context.text_hash = Some(text_hash(&text));
                if state.options.slow_query.is_some() || context.keep_text {
                    context.text = Some(text);
                }
            }
            return reply;
        }
        "graphql" => {
            // A query by GET or POST; a mutation (#27) by POST only.
            let body = match method {
                Method::Get | Method::Head => None,
                Method::Post => Some(read_bytes(request, state.options.max_body)?),
                _ => return Err(HttpError(405, format!("{method} is not allowed here"))),
            };
            context.operation = Some(Operation::Read);
            // A browser that opens the endpoint gets the GraphQL page (#1493): the admin UI's,
            // else the tools app's.
            if body.is_none()
                && !params.has("query")
                && (state.options.ui || state.options.tools)
                && request_header(request, "Accept").is_some_and(|a| a.contains("text/html"))
            {
                let page = if state.options.ui {
                    format!("/$/ui/graphql/{}", segments[0])
                } else {
                    format!("/~/{}/graphql", segments[0])
                };
                let mut reply = Reply::empty(303);
                reply.headers.push(("Location", page));
                return Ok(reply);
            }
            let entry = Arc::clone(&entry);
            let base = format!("{}/{}/api", public_origin(state, request), segments[0]);
            let timeout = context
                .limits
                .timeout(params.get("timeout").map(parse_timeout).transpose()?);
            let kind = request_header(request, "Content-Type").unwrap_or("application/json");
            let graphql = rest::graphql::read_request(&params, body.as_deref().map(|b| (kind, b)))?;
            // A mutation writes as the REST API does: the same rights, quotas and read-only.
            let writes = match rest::graphql::mutates(&graphql) {
                None => None,
                Some(adds) => {
                    context.operation = Some(Operation::Update);
                    if body.is_none() {
                        return Err(HttpError(405, "Send a mutation with POST".to_owned()));
                    }
                    if read_only {
                        return Err(HttpError(405, "The dataset is read-only".to_owned()));
                    }
                    if adds {
                        may_write(state, request, context)?;
                    } else {
                        may_write_as(state, request, context)?;
                    }
                    Some(rest::graphql::Writes {
                        state: Arc::clone(state),
                        options: tripletrail::UpdateOptions {
                            base_iri: None,
                            using: None,
                            readable: context.readable.clone(),
                            writable: context.writable.clone(),
                            deletable: context.deletable.clone(),
                            row_rules: context.row_rules.clone(),
                            substitutions: Vec::new(),
                            substitute_in_sub_selects: false,
                        },
                    })
                }
            };
            let view = View::of(context).reading(languages(request));
            return rest::graphql::answer(state, entry, graphql, &base, timeout, &view, writes);
        }
        "search" => {
            let what = match segments.get(2..) {
                Some([w]) if routes::SEARCH.contains(w) => *w,
                _ => return Err(HttpError(404, "Not found".to_owned())),
            };
            let mut params = params;
            match method {
                Method::Get | Method::Head => {}
                // A long query vector (768 numbers make 17 KB) does not fit in a URL behind
                // most proxies: `similar` also takes its parameters as a form; so do
                // `results`, `values` and `sparql`, whose model may list up to 1,000 `ids`
                // (#1494) or hold a long area (#1645).
                Method::Post if matches!(what, "similar" | "results" | "values" | "sparql") => {
                    let kind = request_header(request, "Content-Type")
                        .and_then(|t| t.split(';').next())
                        .map(str::trim);
                    if !kind.is_some_and(|k| {
                        k.eq_ignore_ascii_case("application/x-www-form-urlencoded")
                    }) {
                        return Err(HttpError(
                            415,
                            "POST takes Content-Type: application/x-www-form-urlencoded".to_owned(),
                        ));
                    }
                    let body = read_body(request, state.options.max_body)?;
                    params = Params(
                        params
                            .0
                            .into_iter()
                            .chain(form_urlencoded::parse(body.as_bytes()).into_owned())
                            .collect(),
                    );
                }
                _ => return Err(HttpError(405, format!("{method} is not allowed here"))),
            }
            context.operation = Some(Operation::Read);
            let entry = Arc::clone(&entry);
            // With `preview=`, the shapes of a preview in place of the dataset's own.
            let _preview = rest::PreviewScope::of(&entry, &params)?;
            // With `profile=`, the shapes of those profiles (#1367).
            let _profile = shapes::ProfileScope::of(state, &entry, &params, &View::of(context))?;
            let timeout = context
                .limits
                .timeout(params.get("timeout").map(parse_timeout).transpose()?);
            // The languages of the names of the keys (#1736) and of the labels (#1775), as for
            // the map's facets.
            let lang = params
                .get("lang")
                .map(str::to_owned)
                .or_else(|| languages(request))
                .unwrap_or_else(|| "en".to_owned());
            let view = View::of(context).reading(Some(lang.clone()));
            match what {
                "classes" => {
                    // Whether the caller may write the records (#82): the Records page edits
                    // only then.
                    let writable = !read_only
                        && view.rows.is_none()
                        && may_write_as(state, request, context).is_ok();
                    return rest::search::classes(state, &entry, &view, writable, &lang);
                }
                // Where a new record of a class can go (#2417).
                "graphs" => {
                    let writable = !read_only
                        && view.rows.is_none()
                        && may_write_as(state, request, context).is_ok();
                    let granted = context.write_grant.as_ref().and_then(|w| w.insert.as_ref());
                    return rest::write_graphs::graphs(
                        state, &entry, &params, &view, granted, writable,
                    );
                }
                // The properties that Meaning searches (#1354).
                "vectors" => return rest::search::vectors(state, &entry, &params, &view),
                // Retrieval for GraphRAG (#219): the resources nearest a vector.
                "similar" => return similar::similar(&entry, &params, timeout, &view),
                "sparql" => return rest::search::query_text(state, &entry, &params, &view),
                "values" => {
                    return rest::search::values(state, &entry, &params, timeout, &view);
                }
                "results" => {
                    return rest::search::results(
                        state,
                        &entry,
                        &params,
                        &public_origin(state, request),
                        segments[0],
                        timeout,
                        &view,
                        &lang,
                    );
                }
                _ => {}
            }
            return rest::search::labels(
                state,
                &entry,
                &params,
                &public_origin(state, request),
                segments[0],
                timeout,
                &view,
            );
        }
        "import" => {
            return import::route(
                state,
                request,
                &segments[2..],
                &params,
                context,
                engine,
                read_only,
            );
        }
        "tiles" if method == Method::Post && segments.get(2..) == Some(&["preview"][..]) => {
            // Proposed shapes to draw the map with (#146): reads, changes nothing.
            context.operation = Some(Operation::Read);
            let entry = Arc::clone(&entry);
            let json = content_type(request).as_deref() == Some("application/json");
            let body = read_body(request, state.options.max_body)?;
            let base = format!("{}/{}/tiles", public_origin(state, request), segments[0]);
            let view = tiles::map_view(state, &entry, View::of(context));
            return tiles::make_preview(state, &entry, &body, json, &base, &view);
        }
        "ogc" if !matches!(method, Method::Get | Method::Head) => {
            return ogc_write(
                state, request, context, &entry, &segments, &params, read_only,
            );
        }
        "ogc" | "tiles" => {
            if !matches!(method, Method::Get | Method::Head) {
                return Err(HttpError(405, format!("{method} is not allowed here")));
            }
            context.operation = Some(Operation::Read);
            let entry = Arc::clone(&entry);
            let base = format!("{}/{}/ogc", public_origin(state, request), segments[0]);
            let timeout = context
                .limits
                .timeout(params.get("timeout").map(parse_timeout).transpose()?);
            let reader = if service == "tiles" {
                tripletrail::shapes::Reader::Map
            } else {
                tripletrail::shapes::Reader::OgcFeatures
            };
            ogc::refresh_collections(state, &entry, reader);
            ogc::wait_for_change(&entry, reader, service, &segments[2..]);
            // The request's end (#878): its queries stop after --map-timeout, or when its client
            // closes the connection; what they made then is not kept.
            let stop = stop::current().unwrap_or_else(|| stop::Stop::new(None).0);
            let _limit = stop.limit(state.options.map_timeout);
            let mut view = tiles::map_view(state, &entry, View::of(context));
            view.stop = Some(Arc::clone(&stop));
            view.turns = true;
            let ended = |reply: Result<Reply, HttpError>| match stop.error() {
                Some(e) => Err(e),
                None => reply,
            };
            if service == "tiles" {
                let base = format!("{}/{}/tiles", public_origin(state, request), segments[0]);
                // The languages of the map's labels (#260): `lang`, else the browser's.
                let lang = params
                    .get("lang")
                    .map(str::to_owned)
                    .or_else(|| languages(request))
                    .unwrap_or_else(|| "en".to_owned());
                return ended(tiles::route(
                    state,
                    request,
                    &entry,
                    &segments[2..],
                    &params,
                    &base,
                    timeout,
                    &view,
                    &lang,
                    // Anonymous (#869): a caller without an agent, or any without
                    // authentication configured.
                    context.caller.as_ref().is_none_or(|c| c.agent.is_none()),
                ))
                .map(|reply| gzipped(request, reply));
            }
            // The language of the facets' labels on the items (#356), as for the tiles.
            let lang = params
                .get("lang")
                .map(str::to_owned)
                .or_else(|| languages(request))
                .unwrap_or_else(|| "en".to_owned());
            // A browser (`text/html` before any JSON type in `Accept`) gets the HTML pages.
            context.vary_accept = true;
            let html_first = accepted(request)
                .iter()
                .take_while(|t| !t.contains("json"))
                .any(|t| t == "text/html" || t == "application/xhtml+xml");
            // JSON-FG when it comes before the other JSON types.
            let fg_first = accepted(request)
                .iter()
                .find(|t| t.contains("json"))
                .is_some_and(|t| t == ogc::JSON_FG);
            return ended(ogc::route(
                state,
                &entry,
                &segments[2..],
                &params,
                &base,
                timeout,
                html_first,
                fg_first,
                &view,
                &lang,
                // Only the OpenAPI definition (#1429) and the conformance classes (#2199) ask.
                if matches!(segments.get(2..), Some(["api" | "conformance"])) {
                    ogc_writes(state, request, context, read_only)
                } else {
                    ogc::Writes::None
                },
                api_security::Security::of(state, &[asked, entry.name.as_str()]),
                context.hides_version,
            ))
            .map(|reply| gzipped(request, reply));
        }
        "shacl" => return shacl_service(state, request, &params, &method, context, engine),
        // A node shape that a graph of the data holds, changed there (#1512).
        "data-shape" => return data_shape(state, request, &params, &method, context, read_only),
        // The Query page's examples and default query text (#262): the operator's files, the
        // same for every caller who may read the dataset.
        "examples" => {
            if !matches!(method, Method::Get | Method::Head) {
                return Err(HttpError(405, format!("{method} is not allowed here")));
            }
            context.operation = Some(Operation::Read);
            let answer = state.options.examples.answer(&[asked, entry.name.as_str()]);
            return Ok(Reply::bytes(
                200,
                "application/json",
                serde_json::to_vec(&answer).unwrap_or_default(),
            ));
        }
        "void" => {
            let entry = Arc::clone(&entry);
            return describe_datasets(
                state,
                request,
                &params,
                &method,
                &[(entry, context.readable.clone())],
            );
        }
        "patch" if method != Method::Post => {
            return Err(HttpError(
                405,
                "POST an RDF Patch (Content-Type: application/rdf-patch)".to_owned(),
            ));
        }
        "data" | "get" => {
            if service == "get" && !matches!(method, Method::Get | Method::Head) {
                return Err(HttpError(405, "Read-only endpoint".to_owned()));
            }
            return graph_store_service(state, request, &params, context, engine, read_only);
        }
        _ => {}
    }

    protocol(
        state,
        request,
        &mut params,
        context,
        engine,
        service,
        path,
        read_only,
    )
}

/// The Graph Store Protocol on a dataset's `engine`, with the caller's rights checked: `/{ds}/data`,
/// and the RDF4J API's `rdf-graphs` (#2286).
pub(crate) fn graph_store_service(
    state: &Arc<State>,
    request: &mut Request,
    params: &Params,
    context: &mut Context,
    engine: &Engine,
    read_only: bool,
) -> Result<Reply, HttpError> {
    let method = request.method().clone();
    let reading = matches!(method, Method::Get | Method::Head);
    if !reading && read_only {
        return Err(HttpError(405, "The dataset is read-only".to_owned()));
    }
    context.operation = Some(if reading {
        Operation::Read
    } else {
        Operation::Upload
    });
    if method == Method::Delete {
        // Removing a graph is how a dataset gets back under its quota.
        may_write_as(state, request, context)?;
    } else if !reading {
        may_write(state, request, context)?;
    }
    let refusal = on_violation::Refusal::of(request, context);
    graph_store(
        engine,
        request,
        &method,
        params,
        context.limits.max_upload,
        context.readable.as_ref(),
        context.writable.as_ref(),
        context.deletable.as_ref(),
        row_view(engine, context)?,
        context.row_rules.as_ref(),
        &refusal,
    )
}

/// The SPARQL Protocol on `engine` (a dataset's, or a workspace's scratch store): the
/// operation is in the query string, a form body or the body itself.
#[allow(clippy::too_many_arguments)]
pub(crate) fn protocol(
    state: &State,
    request: &mut Request,
    params: &mut Params,
    context: &mut Context,
    engine: &Engine,
    service: &str,
    path: &str,
    read_only: bool,
) -> Result<Reply, HttpError> {
    let method = request.method().clone();
    let mut query = None;
    let mut update = None;
    if method == Method::Post {
        // The protocol's bodies are UTF-8.
        if let Some(charset) = request_header(request, "Content-Type").and_then(charset)
            && !charset.eq_ignore_ascii_case("utf-8")
            && !charset.eq_ignore_ascii_case("utf8")
        {
            return Err(HttpError(
                415,
                format!("The body must be UTF-8, not {charset}"),
            ));
        }
        match content_type(request).as_deref() {
            // Fuseki's RDF Patch service (#831): the patch, as the update it makes.
            Some("application/rdf-patch") if service == "patch" => {
                let patch = read_body(request, state.options.max_body)?;
                update = Some(rdf_patch::to_update(&patch).map_err(|e| {
                    HttpError::bad_request(format!("The RDF Patch does not parse: {e}"))
                })?)
            }
            _ if service == "patch" => {
                return Err(HttpError(
                    415,
                    "The patch service takes an RDF Patch: Content-Type: application/rdf-patch"
                        .to_owned(),
                ));
            }
            Some("application/sparql-query") => {
                query = Some(read_body(request, state.options.max_body)?)
            }
            Some("application/sparql-update") if service == "query" => {
                return Err(HttpError(415, queries_only(path)));
            }
            Some("application/sparql-update") => {
                update = Some(read_body(request, state.options.max_body)?)
            }
            Some("application/x-www-form-urlencoded") => {
                let body = read_body(request, state.options.max_body)?;
                params
                    .0
                    .extend(form_urlencoded::parse(body.as_bytes()).into_owned());
            }
            other => {
                return Err(HttpError(
                    415,
                    format!("Unsupported content type {}", other.unwrap_or("(none)")),
                ));
            }
        }
    } else if method != Method::Get && method != Method::Head {
        return Err(HttpError(405, format!("{method} is not allowed here")));
    }
    for name in ["query", "update"] {
        if params.all(name).count() > 1 {
            return Err(HttpError::bad_request(format!(
                "More than one {name} parameter"
            )));
        }
    }
    if (query.is_some() && params.has("query")) || (update.is_some() && params.has("update")) {
        return Err(HttpError::bad_request(
            "The operation is both in the body and in a parameter",
        ));
    }
    let query = query.or_else(|| params.get("query").map(str::to_owned));
    let update = update.or_else(|| params.get("update").map(str::to_owned));
    if update.is_some() {
        browser::cross_site_update(state, request)?;
    }
    // The protocol's dataset: default-graph-uri and named-graph-uri for a query,
    // using-graph-uri and using-named-graph-uri for an update.
    let (default_graphs, named_graphs) = (
        iri_params(params, "default-graph-uri")?,
        iri_params(params, "named-graph-uri")?,
    );
    let (using_graphs, using_named_graphs) = (
        iri_params(params, "using-graph-uri")?,
        iri_params(params, "using-named-graph-uri")?,
    );
    if update.is_some() && !(default_graphs.is_empty() && named_graphs.is_empty()) {
        return Err(HttpError::bad_request(
            "default-graph-uri and named-graph-uri are for queries; updates take using-graph-uri \
             and using-named-graph-uri",
        ));
    }
    if query.is_some() && !(using_graphs.is_empty() && using_named_graphs.is_empty()) {
        return Err(HttpError::bad_request(
            "using-graph-uri and using-named-graph-uri are for updates; queries take \
             default-graph-uri and named-graph-uri",
        ));
    }
    // Values for the operation's variables (#1522): `$name=<term>`, in the query string or
    // the form, for queries and updates.
    let substitutions = request_bindings(params)?;
    if !substitutions.is_empty() && matches!(service, "explain" | "why-empty" | "patch") {
        return Err(HttpError::bad_request(format!(
            "${}: values for variables are for queries and updates, not for {service}",
            substitutions[0].0.as_str()
        )));
    }
    // Relative IRIs resolve against the endpoint's URL.
    let base_iri = format!("{}{path}", origin(state, request));
    let mut query_options = if default_graphs.is_empty() && named_graphs.is_empty() {
        tripletrail::QueryOptions::default()
    } else {
        let mut dataset = tripletrail::oxigraph::sparql::QueryDataset::new();
        dataset.set_default_graph(default_graphs.into_iter().map(GraphName::from).collect());
        dataset.set_available_named_graphs(
            named_graphs
                .into_iter()
                .map(NamedOrBlankNode::from)
                .collect(),
        );
        tripletrail::QueryOptions {
            dataset: Some(dataset),
            ..Default::default()
        }
    };
    query_options.base_iri = Some(base_iri.clone());
    query_options.readable = context.readable.clone();
    query_options.row_rules = context.row_rules.clone();
    if context.row_rules.is_some() && query.is_none() && update.is_none() {
        return Err(HttpError(
            403,
            "Row-level rules limit what you see of this dataset: only SPARQL queries and updates are \
             available to you"
                .to_owned(),
        ));
    }
    let update_options = tripletrail::UpdateOptions {
        base_iri: Some(base_iri),
        using: (!(using_graphs.is_empty() && using_named_graphs.is_empty()))
            .then_some((using_graphs, using_named_graphs)),
        readable: context.readable.clone(),
        writable: context.writable.clone(),
        deletable: context.deletable.clone(),
        row_rules: context.row_rules.clone(),
        substitutions: substitutions.clone(),
        substitute_in_sub_selects: false,
    };
    query_options.substitutions = substitutions;
    // A request may ask for another timeout, up to the dataset's cap: with `?timeout=`, or
    // with `#pragma tt.timeout` in its text (#238; the parameter wins).
    context.hints = query
        .as_deref()
        .or(update.as_deref())
        .and_then(|t| tripletrail::Hints::parse(t).ok())
        .filter(|h| !h.is_empty());
    let hinted = context.hints.and_then(|h| h.timeout);
    let timeout = context.limits.timeout(
        params
            .get("timeout")
            .map(parse_timeout)
            .transpose()?
            .or(hinted),
    );
    let asked = params
        .get("query-memory")
        .map(|v| {
            match limits::bytes("query-memory", &serde_json::Value::String(v.to_owned())) {
                // 0 would mean no limit of the query's own, lifting the dataset's.
                Ok(0) => Err(HttpError::bad_request(
                    "query-memory must be at least one byte".to_owned(),
                )),
                bytes => bytes.map_err(HttpError::bad_request),
            }
        })
        .transpose()?;
    let limited;
    let engine = if asked.is_some() {
        limited = with_query_memory(engine.clone(), &context.limits, asked);
        &limited
    } else {
        engine
    };
    if let Some(text) = query.as_deref().or(update.as_deref()) {
        context.text_hash = Some(text_hash(text));
        if state.options.slow_query.is_some() || context.keep_text {
            context.text = Some(text.to_owned());
        }
    }
    match (service, query, update) {
        ("query" | "sparql" | "explain" | "why-empty", Some(q), None) => {
            context.operation = Some(Operation::Query);
            if service == "why-empty" {
                return why_empty(engine, &q, timeout, &query_options);
            }
            if service == "explain" {
                let (engine, _deadline) = with_deadline(engine, timeout);
                let json = match (&context.row_rules, &context.readable) {
                    // Under row rules (#202), the row count of the query as it would run.
                    (Some(_), _) => engine.explain_restricted(&q, query_options)?,
                    (None, Some(readable)) => engine.explain_readable(&q, readable)?,
                    (None, None) => engine.explain(&q)?,
                };
                return Ok(Reply::bytes(200, "application/json", json.into_bytes()));
            }
            let budget = RowBudget::of(params, context.limits.max_rows)?;
            run_query(engine, &q, request, params, timeout, budget, query_options)
        }
        ("update" | "sparql" | "patch", None, Some(u)) => {
            if method != Method::Post {
                return Err(HttpError(405, "Updates must be POSTed".to_owned()));
            }
            context.operation = Some(Operation::Update);
            if read_only {
                return Err(HttpError(405, "The dataset is read-only".to_owned()));
            }
            if let Some(gate) = context.update_gate.take() {
                gate.allowed?;
                context.access = Some(auth::Access {
                    read: true,
                    write: true,
                    ..Default::default()
                });
                if gate.changes > gate.max {
                    return Err(HttpError(
                        413,
                        format!(
                            "The overlay holds {} changed quads, more than the {} it may hold: \
                             export them (GET …/overlay/patch) and drop them \
                             (DELETE …/overlay/changes)",
                            gate.changes, gate.max
                        ),
                    ));
                }
            }
            may_write_as(state, request, context)?;
            update_within_quota(context, || tripletrail::Engine::update_only_removes(&u))?;
            let (engine, _deadline) = with_deadline(engine, timeout);
            let noted = Arc::new(tripletrail::geo::MixedCrs::default());
            let update = || {
                tripletrail::geo::noting_mixed_crs(Some(Arc::clone(&noted)), || {
                    engine.update_counted(&u, &update_options)
                })
            };
            #[cfg(feature = "otel")]
            let counts = otel::step("sparql.update", update);
            #[cfg(not(feature = "otel"))]
            let counts = update();
            match counts {
                Ok(counts) => {
                    let mut reply = update_answer(request, context, counts);
                    let warnings: Vec<String> = noted.warning().into_iter().collect();
                    reply.headers.extend(warning_header("update", &warnings));
                    Ok(reply)
                }
                Err(e) => on_violation::Refusal::of(request, context).answer(e),
            }
        }
        (_, Some(_), Some(_)) => Err(HttpError::bad_request("Both a query and an update")),
        ("query", None, Some(_)) => Err(HttpError::bad_request(queries_only(path))),
        ("query" | "sparql" | "update", None, None)
            if matches!(method, Method::Get | Method::Head) =>
        {
            let name = context
                .dataset
                .as_ref()
                .map(|e| e.name.clone())
                .unwrap_or_default();
            describe_service(
                state,
                engine,
                request,
                params,
                path,
                &name,
                read_only || service == "query",
                context.readable.as_ref(),
            )
        }
        _ => Err(HttpError::bad_request(format!(
            "Missing the {} parameter",
            if service == "update" {
                "update"
            } else {
                "query"
            }
        ))),
    }
}

/// Why an update sent to `path`, an address that takes queries only, is refused.
fn queries_only(path: &str) -> String {
    let dataset = path.rsplit_once('/').map_or("", |(dataset, _)| dataset);
    format!(
        "{path} takes queries only: send updates to {dataset}/update, or to {dataset}, which takes both"
    )
}

/// The `$name=<term>` parameters of a SPARQL Protocol request (#1522): values for the
/// variables of its query or update, each one term in N-Triples syntax, an IRI or a literal.
/// The term is parsed, never written into the query, so no value can change what the query
/// does.
fn request_bindings(
    params: &Params,
) -> Result<
    Vec<(
        tripletrail::oxigraph::model::Variable,
        tripletrail::oxigraph::model::Term,
    )>,
    HttpError,
> {
    use std::str::FromStr;
    use tripletrail::oxigraph::model::{Term, Variable};
    let mut out: Vec<(Variable, Term)> = Vec::new();
    for (name, value) in &params.0 {
        let Some(name) = name.strip_prefix('$') else {
            continue;
        };
        let variable = Variable::new(name)
            .map_err(|_| HttpError::bad_request(format!("${name}: not a SPARQL variable name")))?;
        if out.iter().any(|(v, _)| *v == variable) {
            return Err(HttpError::bad_request(format!(
                "${name}: one value per variable"
            )));
        }
        let term = Term::from_str(value.trim()).map_err(|e| {
            HttpError::bad_request(format!(
                "${name}: not one term in N-Triples syntax (an IRI <…> or a literal \"…\"): {e}"
            ))
        })?;
        match term {
            Term::NamedNode(_) | Term::Literal(_) => out.push((variable, term)),
            Term::BlankNode(_) => {
                return Err(HttpError::bad_request(format!(
                    "${name}: a blank node is not a value here (its label means nothing to the \
                     server); give an IRI or a literal"
                )));
            }
            #[allow(unreachable_patterns)]
            _ => {
                return Err(HttpError::bad_request(format!(
                    "${name}: give an IRI or a literal"
                )));
            }
        }
    }
    Ok(out)
}

/// The answer to a SPARQL update that succeeded. What it changed (#1521) goes in the
/// `TripleTrail-Added` and `TripleTrail-Removed` headers, and with `Accept: application/json`
/// in a JSON body. Without that, the body is Fuseki's page with 200: clients written against
/// Fuseki check for 200 (the protocol allows 204 too). A caller who may not read the whole
/// dataset is told nothing of it (DR 0020): a count of 0 would say that a quad was there.
fn update_answer(
    request: &Request,
    context: &Context,
    counts: Option<tripletrail::UpdateCounts>,
) -> Reply {
    let counts = counts.filter(|_| context.reads_all());
    let json = request_header(request, "Accept").is_some_and(|a| {
        a.split(',')
            .any(|t| t.split(';').next().unwrap_or("").trim() == "application/json")
    });
    let mut reply = if json {
        let body = match counts {
            Some(c) => serde_json::json!({ "added": c.added, "removed": c.removed }),
            None => serde_json::json!({}),
        };
        Reply::bytes(200, "application/json", body.to_string().into_bytes())
    } else {
        Reply::bytes(
            200,
            "text/html; charset=utf-8",
            UPDATE_SUCCEEDED.as_bytes().to_vec(),
        )
    };
    if let Some(c) = counts {
        reply
            .headers
            .push(("TripleTrail-Added", c.added.to_string()));
        reply
            .headers
            .push(("TripleTrail-Removed", c.removed.to_string()));
    }
    reply.headers.push(("Vary", "Accept".to_owned()));
    reply
}

/// The `TripleTrail-Warning` header with `warnings` of a query or update, which the log has too;
/// `None` without any.
fn warning_header(of: &str, warnings: &[String]) -> Option<(&'static str, String)> {
    if warnings.is_empty() {
        return None;
    }
    for warning in warnings {
        eprintln!("{of}: {warning}");
    }
    // A header holds ASCII; a name in another script is percent-encoded.
    let text = warnings.join(" ");
    let ascii = text.chars().fold(String::new(), |mut out, c| {
        if c.is_ascii() {
            out.push(c);
        } else {
            out.push_str(&crate::rest::percent_encode(c.encode_utf8(&mut [0; 4])));
        }
        out
    });
    Some(("TripleTrail-Warning", ascii))
}

/// The base IRI of [`Options::base_iris`] that `url` falls under (the longest), and its
/// dataset.
fn base_iri<'a>(state: &'a State, url: &str) -> Option<&'a (String, String)> {
    state
        .options
        .base_iris
        .iter()
        .filter(|(prefix, _)| url.starts_with(prefix.as_str()))
        .max_by_key(|(prefix, _)| prefix.len())
}

/// A link to `iri` in a page: the IRI itself when this server dereferences it.
fn local_href(state: &State, iri: &str) -> Option<String> {
    base_iri(state, iri).map(|_| iri.to_owned())
}

/// A request for none of the server's own paths: a resource under a base IRI (Linked Data),
/// or 404.
fn dereference(
    state: &Arc<State>,
    request: &Request,
    params: &Params,
    method: &Method,
    path: &str,
    context: &mut Context,
) -> Result<Reply, HttpError> {
    let url = format!("{}{path}", origin(state, request));
    let Some((_, dataset)) = base_iri(state, &url) else {
        return Err(HttpError(404, format!("No dataset or service at {path}")));
    };
    if !matches!(method, Method::Get | Method::Head) {
        return Err(HttpError(405, format!("{method} is not allowed here")));
    }
    let entry = find(state, context, dataset, "No dataset ")?;
    warm_row_rules(state, &entry);
    check_access(
        state,
        context,
        &[dataset, entry.name.as_str()],
        matches!(method, Method::Get | Method::Head),
        matches!(method, Method::Get | Method::Head),
    )?;
    let engine = entry.engine.clone();
    use_dataset(state, context, &entry)?;
    context.operation = Some(Operation::Read);
    let readable = context.readable.clone();
    let view = View::of(context);
    // Under row rules (#202), one view without what they hide, for every lookup below.
    let rows = row_view(&engine, context)?;
    // Clients send a letter outside ASCII percent-encoded: `/id/Li%C3%A8ge` is the resource
    // `/id/Liège`, unless something is known about the IRI as it was sent (#2626).
    let sent = url;
    let known = |url: &str| -> Result<bool, HttpError> {
        let stem = linked_data::split_suffix(url).map(|(stem, _)| stem);
        for iri in [Some(url), stem].into_iter().flatten() {
            if let Ok(iri) = NamedNode::new(iri)
                && linked_data::known(&engine, &iri, readable.as_ref(), rows.as_ref())?
            {
                return Ok(true);
            }
        }
        Ok(false)
    };
    let url = match linked_data::letters_decoded(&sent) {
        Some(decoded) if !known(&sent)? && known(&decoded)? => decoded,
        _ => sent.clone(),
    };
    // `/op/BE1.ttl` is the Turtle document of `/op/BE1`, unless `/op/BE1.ttl` is itself a
    // resource (has triples) and `/op/BE1` is not.
    let (iri, suffix) = match linked_data::split_suffix(&url) {
        Some((stem, doc)) => {
            let full = NamedNode::new(url.as_str()).ok();
            let stem_node = NamedNode::new(stem).ok();
            let known = |n: &Option<NamedNode>| {
                n.as_ref().is_some_and(|n| {
                    let in_view = |q: &tripletrail::oxigraph::model::Quad| {
                        readable
                            .as_ref()
                            .is_none_or(|r| r.contains(q.graph_name.as_ref()))
                    };
                    match &rows {
                        Some(view) => view
                            .quads_for_pattern(Some(n.as_ref().into()), None, None, None)
                            .any(|q| in_view(&q)),
                        None => engine
                            .store()
                            .quads_for_pattern(Some(n.as_ref().into()), None, None, None)
                            .filter_map(Result::ok)
                            .any(|q| in_view(&q)),
                    }
                })
            };
            if !known(&stem_node) && known(&full) {
                (url.clone(), None)
            } else {
                (stem.to_owned(), Some(doc))
            }
        }
        None => (url.clone(), None),
    };
    let doc = match suffix {
        Some(doc) => doc,
        None => linked_data::negotiate(request, params)?,
    };
    // Where the resource's documents are: headers have the address as it was sent, in ASCII.
    let address = match (suffix, linked_data::split_suffix(&sent)) {
        (Some(_), Some((stem, _))) => stem.to_owned(),
        _ => sent.clone(),
    };
    if state.options.see_other && suffix.is_none() && params.0.is_empty() {
        return Ok(linked_data::see_other(&address, doc));
    }
    let node = NamedNode::new(iri.as_str())
        .map_err(|e| HttpError::bad_request(format!("Invalid IRI {iri}: {e}")))?;
    let describe_path = format!("/{}/describe", entry.name);
    // With `profile=`, the shapes of those profiles (#1367), kept in the links: through the
    // describe page, as a resource's own address takes no parameters on to the next one.
    let _profile = shapes::ProfileScope::of(state, &entry, params, &view)?;
    // After a write, the page answers from the profile kept from before it (#1539).
    let _kept = shapes::KeptProfile::scope();
    let profiles = shapes::asked_profiles(tripletrail::shapes::Reader::Describe);
    let describe_url = |other: &str| {
        let mut query = form_urlencoded::Serializer::new(String::new());
        query.append_pair("iri", other);
        for p in &profiles {
            query.append_pair("profile", p.as_str());
        }
        format!("{describe_path}?{}", query.finish())
    };
    let href = |other: &str| match profiles.is_empty() {
        true => local_href(state, other).unwrap_or_else(|| describe_url(other)),
        false => describe_url(other),
    };
    let shapes = || shapes::projected(state, &entry, tripletrail::shapes::Reader::Describe, &view);
    // With the tools app, a browser that asks for the resource's own IRI gets the app's
    // describe page in place (#43): the address keeps the IRI. The bare page stays for
    // `?format=html`, the `.html` document and `--see-other`'s 303 to it.
    let in_place = state.options.tools
        && doc == linked_data::Doc::Html
        && suffix.is_none()
        && params.0.is_empty();
    let reply = linked_data::answer(
        request,
        &linked_data::Answer {
            engine: &engine,
            iri: node,
            doc,
            links: linked_data::Links::Suffix(address),
            attached: entry.attached,
            href: &href,
            readable: readable.as_ref(),
            rows: rows.as_ref(),
            shapes: &shapes,
            ui: state.options.ui || state.options.tools,
            tools: state.options.tools,
            offered: state.options.tools_config.tools_of(&entry.name),
            brand: &state.options.branding,
            scripts: ui::page_scripts(&state.options),
            dataset: &entry.name,
            basemap: state.options.map_tiles.as_deref().map(|t| {
                (
                    t,
                    state.options.map_attribution.as_deref().unwrap_or_default(),
                )
            }),
        },
    )?;
    // Only a resource that is there: an unknown one keeps its 404.
    if in_place && reply.status == 200 {
        let mut page = ui::tools_describe_in_place(state, request, &entry.name, &iri);
        // The links to the resource's other formats stay.
        page.headers.extend(
            reply
                .headers
                .into_iter()
                .filter(|(name, _)| *name == "Link"),
        );
        return Ok(page);
    }
    Ok(reply)
}

/// The SPARQL Service Description of the endpoint at `path`, for a `GET` without a query or
/// an update. A browser (`text/html` before any RDF type in `Accept`) is sent to the UI.
/// A caller that reads some graphs only (#201) sees only those listed (#203).
#[allow(clippy::too_many_arguments)]
fn describe_service(
    state: &State,
    engine: &Engine,
    request: &Request,
    params: &Params,
    path: &str,
    name: &str,
    read_only: bool,
    readable: Option<&tripletrail::ReadableGraphs>,
) -> Result<Reply, HttpError> {
    let html_first = accepted(request)
        .iter()
        .take_while(|t| RdfFormat::from_media_type(t).is_none())
        .any(|t| t == "text/html" || t == "application/xhtml+xml");
    if html_first && (state.options.ui || state.options.tools) {
        let mut reply = Reply::empty(302);
        reply
            .headers
            .push(("Location", ui::home(&state.options).to_owned()));
        return Ok(reply);
    }
    // Any RDF format: the description has only default-graph triples.
    let format = rdf_format(request, params, RdfFormat::Turtle, true)?;
    let origin = public_origin(state, request);
    let endpoint = service_description::Endpoint {
        url: format!("{origin}{path}"),
        engine,
        read_only,
        void: void::dataset_iri(&origin, name),
        readable,
    };
    let graph = service_description::describe(&endpoint)?;
    let body = service_description::serialize(&graph, format)?;
    Ok(Reply::bytes(200, format.media_type(), body))
}

/// `/{ds}/why-empty` (#724): why `query` has no results, as JSON hints. Its probes run as
/// the caller's queries do: under its view (graph grants, row rules) and its timeout, each
/// with a small `LIMIT`. Nothing of this runs for a query that doesn't ask.
fn why_empty(
    engine: &Engine,
    query: &str,
    timeout: Option<Duration>,
    options: &tripletrail::QueryOptions,
) -> Result<Reply, HttpError> {
    let (engine, _deadline) = with_deadline(engine, timeout);
    // Why a probe failed: the query's own answer would have the same status.
    let mut failed = None;
    let mut run =
        |text: &str| -> Result<Vec<Vec<Option<tripletrail::oxigraph::model::Term>>>, String> {
            let rows = match engine.query_with_options(text, options.clone()) {
                Ok(QueryResults::Solutions(rows)) => rows
                    .map(|r| r.map(|r| r.values().to_vec()))
                    .collect::<Result<_, _>>()
                    .map_err(tripletrail::Error::from),
                Ok(_) => return Err("a probe is a SELECT query".to_owned()),
                Err(e) => Err(e),
            };
            rows.map_err(|e| {
                let message = e.to_string();
                failed = Some(HttpError::from(e));
                message
            })
        };
    let found = tripletrail::why_empty::explain(query, options.base_iri.as_deref(), &mut run);
    let found = found.map_err(|e| failed.unwrap_or_else(|| HttpError::bad_request(e)))?;
    let hints: Vec<serde_json::Value> = found
        .hints
        .iter()
        .map(|h| {
            serde_json::json!({
                "kind": h.kind,
                "pattern": h.pattern,
                "message": h.message,
                "suggestion": h.suggestion,
                "examples": h.examples,
            })
        })
        .collect();
    let answer = serde_json::json!({ "hasResults": found.has_results, "hints": hints });
    Ok(Reply::bytes(
        200,
        "application/json",
        answer.to_string().into_bytes(),
    ))
}

/// The VoID description of `entries` (`/.well-known/void`, `/{ds}/void`), in the RDF format
/// asked for (Turtle by default).
fn describe_datasets(
    state: &State,
    request: &Request,
    params: &Params,
    method: &Method,
    entries: &[(Arc<Entry>, Option<ReadableGraphs>)],
) -> Result<Reply, HttpError> {
    if !matches!(method, Method::Get | Method::Head) {
        return Err(HttpError(405, format!("{method} is not allowed here")));
    }
    let format = rdf_format(request, params, RdfFormat::Turtle, true)?;
    let origin = public_origin(state, request);
    let mut triples = Vec::new();
    for (entry, readable) in entries {
        triples.extend(void::describe(
            &origin,
            &entry.name,
            &entry.engine,
            readable.as_ref(),
        )?);
    }
    let body = service_description::serialize(&triples, format)?;
    Ok(Reply::bytes(200, format.media_type(), body))
}

/// `scheme://host[:port]` the client used, from `X-Forwarded-Proto` / `X-Forwarded-Host`
/// behind a proxy, else `Host`.
pub(crate) fn origin(state: &State, request: &Request) -> String {
    let direct = if is_https(state, request) {
        "https"
    } else {
        "http"
    };
    let scheme = request_header(request, "X-Forwarded-Proto")
        .and_then(|p| p.split(',').next())
        .map_or(direct, str::trim);
    let host = request_header(request, "X-Forwarded-Host")
        .and_then(|h| h.split(',').next())
        .or_else(|| request_header(request, "Host"))
        .map_or("localhost", str::trim);
    format!("{scheme}://{host}")
}

/// [`origin`] and `--base-path` (#588): where a client finds the server's own paths, for the
/// URLs the server's answers link to. IRIs (a base IRI, Linked Data) keep to [`origin`].
pub(crate) fn public_origin(state: &State, request: &Request) -> String {
    origin(state, request) + &state.options.base_path
}

/// The answer to a request for `name` while the dataset it means is still being opened
/// (#1580): 503, or what a caller without access to it gets once it is open.
fn still_opening(state: &State, context: &mut Context, name: &str, dataset: &str) -> HttpError {
    match check_access(state, context, &[name, dataset], true, true) {
        Ok(()) => admin::being_opened(name),
        Err(e) => e,
    }
}

/// The dataset a name means, or the error for one that is still being opened or does not
/// exist (`unknown` and the name).
fn find(
    state: &State,
    context: &mut Context,
    name: &str,
    unknown: &str,
) -> Result<Arc<Entry>, HttpError> {
    let registry = state.registry.read_unpoisoned();
    if let Some(entry) = registry.resolve(name) {
        return Ok(entry);
    }
    let opening = registry.opening(name).map(str::to_owned);
    drop(registry);
    Err(match opening {
        Some(dataset) => still_opening(state, context, name, &dataset),
        None => HttpError(404, format!("{unknown}{name}")),
    })
}

/// Refuses the request unless its caller may read the dataset (`names`: the name asked for,
/// perhaps an alias, then the dataset's own), and records what it may do. A caller that may
/// read only some graphs (#201) passes only where `partial_ok`: the services that keep to
/// those graphs. Only there may a caller write some graphs only.
///
/// Row rules (#202) are taken only where `rows_ok`: the SPARQL query endpoint, for now.
/// Elsewhere a caller they apply to is refused.
fn check_access(
    state: &State,
    context: &mut Context,
    names: &[&str],
    partial_ok: bool,
    rows_ok: bool,
) -> Result<(), HttpError> {
    let (Some(auth), Some(caller)) = (&state.auth, &context.caller) else {
        return Ok(());
    };
    let access = auth.access(caller, names);
    let name = names.last().copied().unwrap_or_default();
    // A caller that appends without reading (#1520) reads only what a policy lets it read:
    // perhaps nothing.
    let appends_only = !access.read && !access.partial && access.appends();
    if access.partial || appends_only {
        if !partial_ok {
            return Err(auth::refuse(
                caller,
                &format!(
                    "You may read only some graphs of {name}: use the SPARQL query endpoint, \
                     the Graph Store Protocol or describe"
                ),
            ));
        }
        context.readable = Some(auth.readable_graphs(caller, names));
    } else if !access.read {
        return Err(auth::refuse(
            caller,
            &format!("No policy gives you access to {name}"),
        ));
    }
    // Writes to some graphs only, or appends (#1520), where they are checked graph by graph;
    // elsewhere they are refused.
    // Read once, for the route's checks and the store's alike: read twice, a policy swapped
    // in between let the route allow a write that the store's commit check then refused.
    context.write_grant = access.limited_write().then(|| WriteSets {
        insert: (!access.append).then(|| auth.appendable_graphs(caller, names)),
        remove: Some(auth.writable_graphs(caller, names)),
    });
    if let Some(grant) = &context.write_grant
        && partial_ok
    {
        context.writable = grant.insert.clone();
        if access.appends() {
            context.deletable = grant.remove.clone();
        }
    }
    if let Some(rules) = row_rules_of(auth, caller, names, context.readable.as_ref()) {
        if !rows_ok {
            return Err(auth::refuse(
                caller,
                &format!(
                    "Row-level rules limit what you see of {name}: use the SPARQL query \
                     endpoint"
                ),
            ));
        }
        context.row_rules = Some(rules);
    }
    context.access = Some(access);
    Ok(())
}

/// The row rules (#202) of `caller` on the dataset, judged over the graphs it may read
/// (`readable`; `None`: every graph).
fn row_rules_of(
    auth: &auth::Auth,
    caller: &auth::Caller,
    names: &[&str],
    readable: Option<&ReadableGraphs>,
) -> Option<tripletrail::RowRules> {
    let (shapes, rules) = auth.row_rules(caller, names)?;
    let graphs: Option<Vec<GraphName>> = readable.map(|r| {
        r.default_graph
            .then_some(GraphName::DefaultGraph)
            .into_iter()
            .chain(r.named.iter().cloned().map(GraphName::NamedNode))
            .collect()
    });
    Some(tripletrail::RowRules {
        shapes,
        rules,
        agent: caller.agent.clone(),
        graphs,
    })
}

/// Once per read of the access configuration, starts the compute of the row rules many callers
/// of the dataset share, in the background (enterprise #110), so that the first reads under
/// them do not wait for it: the anonymous caller's, and those of every group of a policy with
/// row rules.
pub(crate) fn warm_row_rules(state: &State, entry: &admin::Entry) {
    let Some(auth) = &state.auth else {
        return;
    };
    let loads = auth.loads();
    if entry.rules_warmed.swap(loads, Ordering::Relaxed) == loads
        || !tripletrail::row_policies_available()
        || !auth.has_row_rules()
    {
        return;
    }
    if let Some(warning) = entailment_warning(state, entry, None) {
        eprintln!("warning: {warning}");
    }
    let names = [entry.name.as_str()];
    for caller in auth.shared_callers(&names) {
        let access = auth.access(&caller, &names);
        if !(access.read || access.partial) {
            continue;
        }
        let readable = access
            .partial
            .then(|| auth.readable_graphs(&caller, &names));
        if let Some(rules) = row_rules_of(auth, &caller, &names, readable.as_ref()) {
            entry.engine.warm_row_rules(rules);
        }
    }
}

/// What an admin should know of a dataset with row rules whose entailment is kept in a graph with
/// a name of its own, or was until now (`before`): only the server that keeps it there leaves
/// that graph out of what callers under row rules read.
pub(crate) fn entailment_warning(
    state: &State,
    entry: &admin::Entry,
    before: Option<&NamedNode>,
) -> Option<String> {
    let kept = entry.engine.rdfs_entailment();
    let graph = kept.as_ref().or(before)?.as_str();
    if graph == tripletrail::INFERRED_GRAPH
        || !state.auth.as_ref()?.hides_rows_of(&[entry.name.as_str()])
    {
        return None;
    }
    let name = &entry.name;
    Some(if kept.is_some() {
        format!(
            "{name} has row rules and keeps its entailment in <{graph}>. Callers under row rules do \
             not read that graph here, but they do on a replica, and on a server that no longer \
             keeps the entailment. Keep it in <{}>, which every server leaves out",
            tripletrail::INFERRED_GRAPH
        )
    } else {
        format!(
            "{name} has row rules, and callers under them now read <{graph}>, which holds what was \
             entailed from every row. Remove it with DROP GRAPH <{graph}>"
        )
    })
}

/// What a caller sees of a dataset: the graphs it may read (#203; all without) and the row
/// rules that hide rows of them (#202; none without).
#[derive(Clone, Debug, Default)]
pub(crate) struct View {
    pub(crate) graphs: Option<ReadableGraphs>,
    pub(crate) rows: Option<tripletrail::RowRules>,
    /// The memory one query the server runs for the request may hold (#771): the dataset's
    /// `queryMemory`, as a SPARQL request's query has it, for the queries of the map, the OGC
    /// API, REST and search, which read through this view. `None`: the server's
    /// `--query-memory` alone. Not part of [`View::fingerprint`]: it changes no answer.
    pub(crate) query_memory: Option<u64>,
    /// The end of the request the view reads for (#878): its queries stop with it, when its
    /// client goes away or, for the map and the OGC API, it runs past `--map-timeout`. Not part of [`View::fingerprint`].
    pub(crate) stop: Option<Arc<stop::Stop>>,
    /// Whether its queries wait for a turn among those of the map's requests (#1544). Not part
    /// of [`View::fingerprint`].
    pub(crate) turns: bool,
    /// Where the request's time goes, for the slow query log (#885): its queries and steps
    /// are added here. Not part of [`View::fingerprint`].
    pub(crate) steps: Option<slow_log::Steps>,
    /// The languages of the request's reader (`Accept-Language`, or the search's `lang`), the
    /// most wanted first, separated by commas, for the labels of resources that have them in
    /// several (#1775, #2058); English when it says none.
    /// Not part of [`View::fingerprint`]: what is kept for a view holds no such label.
    pub(crate) lang: Option<String>,
}

impl View {
    /// This view for a reader of `lang`.
    pub(crate) fn reading(self, lang: Option<String>) -> Self {
        Self { lang, ..self }
    }

    /// The languages to pick labels in ([`tiles::label_rank`]).
    pub(crate) fn language(&self) -> &str {
        self.lang.as_deref().unwrap_or("en")
    }

    /// What `context`'s caller sees, with the dataset's query memory.
    pub(crate) fn of(context: &Context) -> Self {
        Self {
            graphs: context.readable.clone(),
            rows: context.row_rules.clone(),
            query_memory: context.limits.query_memory(None),
            stop: stop::current(),
            turns: false,
            steps: context.steps.clone(),
            lang: None,
        }
    }

    /// This view for one of `n` queries run at once (#771): each may hold an `n`th of its
    /// query memory, so that together they hold no more than one would.
    pub(crate) fn share(&self, n: usize) -> Self {
        let mut part = self.clone();
        if n > 1 {
            part.query_memory = self
                .query_memory
                .filter(|&b| b > 0)
                .map(|b| (b / n as u64).max(1));
        }
        part
    }

    /// `engine` with this view's query memory (#771), for a query run under it: past it, the
    /// query fails with 503 as a SPARQL query does, rather than grow the server's memory.
    pub(crate) fn engine(&self, engine: &Engine) -> Engine {
        // The request's token, which a query's own timeout takes a child of (#878).
        let engine = match &self.stop {
            Some(stop) => engine.with_cancellation_token(stop.token().clone()),
            None => engine.clone(),
        };
        match self.query_memory.filter(|&b| b > 0) {
            Some(bytes) => engine.with_query_memory(usize::try_from(bytes).unwrap_or(usize::MAX)),
            None => engine,
        }
    }

    /// This view for work that outlives the request: not stopped with it (#878).
    pub(crate) fn detached(&self) -> Self {
        Self {
            stop: None,
            turns: false,
            steps: None,
            ..self.clone()
        }
    }

    /// The answer of a query of a request that was stopped, in place of `e`: what the query
    /// failed with then is the request's end, not a timeout of the query's own (#878).
    pub(crate) fn stopped_or(&self, e: HttpError) -> HttpError {
        self.stop.as_ref().and_then(|s| s.error()).unwrap_or(e)
    }

    /// Runs `f` as the step `name` of the request, for the slow query log (#885).
    pub(crate) fn step<T>(&self, name: &'static str, f: impl FnOnce() -> T) -> T {
        match &self.steps {
            Some(steps) => steps.time(name, f),
            None => f(),
        }
    }

    /// Runs `f`, the request's own query `text`, as a step of it (#885).
    pub(crate) fn query_step<T>(&self, text: &str, f: impl FnOnce() -> T) -> T {
        match &self.steps {
            Some(steps) => steps.query(text, f),
            None => f(),
        }
    }

    /// The request's end as an error, when it was stopped (#878).
    pub(crate) fn check(&self) -> Result<(), HttpError> {
        match self.stop.as_ref().and_then(|s| s.error()) {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Whether anything is hidden.
    pub(crate) fn limited(&self) -> bool {
        self.graphs.is_some() || self.rows.is_some()
    }

    /// Whether what was made from the data before a write may answer this caller after it, until
    /// it is made again: not under row rules or hidden properties, which are judged on the data as
    /// it is.
    pub(crate) fn may_lag(&self) -> bool {
        self.rows.is_none()
    }

    /// The generation of the store that reads under this view see, for keeping what is made from
    /// them. Under row rules it may be the one before, while what they hide is worked out after a
    /// write ([`tripletrail::Engine::row_read`]): what was read then is right for that one only.
    /// `None` when the store has none, or when that failed.
    pub(crate) fn generation(&self, entry: &admin::Entry) -> Option<u64> {
        let tripletrail::store::Dataset::TripleTrail(store) = entry.engine.store() else {
            return None;
        };
        match &self.rows {
            None => Some(store.generation()),
            Some(rules) => self
                .engine(&entry.engine)
                .row_read(rules)
                .ok()?
                .0
                .generation(),
        }
    }

    /// A key for what this view shows, for anything cached from a read under it; `None`
    /// when nothing is hidden.
    pub(crate) fn fingerprint(&self) -> Option<u64> {
        if !self.limited() {
            return None;
        }
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.graphs
            .as_ref()
            .map(ReadableGraphs::fingerprint)
            .hash(&mut hasher);
        self.rows
            .as_ref()
            .map(tripletrail::RowRules::fingerprint)
            .hash(&mut hasher);
        Some(hasher.finish())
    }

    /// Query options that read this view only.
    pub(crate) fn options(&self) -> tripletrail::QueryOptions {
        tripletrail::QueryOptions {
            readable: self.graphs.clone(),
            row_rules: self.rows.clone(),
            ..Default::default()
        }
    }
}

/// Whether `caller` may read the dataset; always without authentication. Not for a caller
/// with row rules (#202): what reads through this sees the whole dataset.
pub(crate) fn may_read(state: &State, caller: Option<&auth::Caller>, names: &[&str]) -> bool {
    match (&state.auth, caller) {
        (Some(auth), Some(caller)) => {
            auth.access(caller, names).read && auth.row_rules(caller, names).is_none()
        }
        _ => true,
    }
}

/// The databases that the lifts `caller` runs on this server may read: the administrator's
/// connections, for who may query a dataset without limits, as for a `SERVICE` in a query.
pub(crate) fn lift_databases(state: &State, caller: Option<&auth::Caller>) -> lift::LiftDatabases {
    #[cfg(feature = "postgres")]
    {
        let allowed = caller.is_none() || {
            let registry = state.registry.read_unpoisoned();
            let mut names = registry.datasets.keys();
            names.any(|name| may_read(state, caller, &[name]))
        };
        lift::LiftDatabases::Named(Arc::new(database_sources::ForLifts::new(
            &state.options.database_sources,
            state.fx.as_ref().and_then(|fx| fx.databases.clone()),
            allowed,
        )))
    }
    #[cfg(not(feature = "postgres"))]
    {
        let _ = (state, caller);
        lift::LiftDatabases::None
    }
}

/// Whether `caller` may read the dataset or some of its graphs (#201), for the listings of
/// datasets: `Some(None)` all of it, `Some(Some(graphs))` only those graphs, `None` nothing.
pub(crate) fn may_list(
    state: &State,
    caller: Option<&auth::Caller>,
    names: &[&str],
) -> Option<Option<ReadableGraphs>> {
    match (&state.auth, caller) {
        (Some(auth), Some(caller)) => {
            let access = auth.access(caller, names);
            if (access.read || access.partial) && auth.row_rules(caller, names).is_some() {
                // Row rules (#202): listed, but as a view of nothing, so no count or graph
                // shows what they hide.
                Some(Some(ReadableGraphs::default()))
            } else if access.read {
                Some(None)
            } else if access.partial {
                Some(Some(auth.readable_graphs(caller, names)))
            } else {
                None
            }
        }
        _ => Some(None),
    }
}

/// Refuses a write unless the caller may write (see [`may_write_as`]) and the dataset is
/// within its disk and memory quotas.
fn may_write(state: &State, request: &Request, context: &Context) -> Result<(), HttpError> {
    may_write_as(state, request, context)?;
    within_quota(context)
}

/// Refuses a write that may add data while the dataset is over its disk or memory quota.
pub(crate) fn within_quota(context: &Context) -> Result<(), HttpError> {
    match &context.dataset {
        Some(entry) => limits::check_quota(entry, &context.limits),
        None => Ok(()),
    }
}

/// Refuses an update that may add data while the dataset is over its disk or memory quota.
/// `only_removes` (which parses the update) runs only when the dataset is over a quota.
pub(crate) fn update_within_quota(
    context: &Context,
    only_removes: impl FnOnce() -> bool,
) -> Result<(), HttpError> {
    match &context.dataset {
        Some(entry) => limits::check_quota_unless(entry, &context.limits, only_removes),
        None => Ok(()),
    }
}

/// Refuses a write unless the caller is in a writer or admin group (with authentication
/// configured) or, without it, no update token is set or the request carries the update or
/// the admin token; and, while this server holds a lease on the dataset, past its deadline.
pub(crate) fn may_write_as(
    state: &State,
    request: &Request,
    context: &Context,
) -> Result<(), HttpError> {
    may_write_by_rights(state, request, context)?;
    #[cfg(feature = "enterprise")]
    audit::may_change(state)?;
    // A leader whose lease ran out takes no write (#778).
    #[cfg(feature = "replication")]
    if let Some(entry) = &context.dataset {
        replication::check_lease(state, &entry.name)?;
    }
    Ok(())
}

fn may_write_by_rights(
    state: &State,
    request: &Request,
    context: &Context,
) -> Result<(), HttpError> {
    if let Some(caller) = &context.caller {
        // A caller that may write some graphs (#201) is let through where `writable` is set:
        // the engine and the Graph Store Protocol check each graph written.
        // So is one that appends (#1520), where `deletable` is set.
        return if context.access.is_some_and(|a| a.write)
            || context.limited_write()
            || (state.options.unchecked_route_writes && context.write_grant.is_some())
        {
            Ok(())
        } else {
            Err(auth::refuse(
                caller,
                "Writing here needs a policy with sg:writeAllGraphs, sg:writeGraph, \
                 sg:appendAllGraphs or sg:appendGraph, or the group tripletrail:writer",
            ))
        };
    }
    let Some(token) = &state.options.update_token else {
        return Ok(());
    };
    if admin::bearer_is(request, token)
        || state
            .options
            .admin_token
            .as_deref()
            .is_some_and(|t| admin::bearer_is(request, t))
    {
        return Ok(());
    }
    Err(HttpError(
        401,
        "Writes need the update token: Authorization: Bearer <token>".to_owned(),
    ))
}

/// `GET` and `PATCH /{ds}/data-shape?shape=IRI` (#1512), see [`shapes::in_data`].
fn data_shape(
    state: &State,
    request: &mut Request,
    params: &Params,
    method: &Method,
    context: &mut Context,
    read_only: bool,
) -> Result<Reply, HttpError> {
    let reading = matches!(method, Method::Get | Method::Head);
    if !reading && *method != Method::Patch {
        let mut reply = Reply::bytes(
            405,
            "text/plain; charset=utf-8",
            b"GET or PATCH a shape here".to_vec(),
        );
        reply.headers.push(("Allow", "GET, HEAD, PATCH".to_owned()));
        return Ok(reply);
    }
    context.operation = Some(if reading {
        Operation::Read
    } else {
        Operation::Update
    });
    let entry = context
        .dataset
        .clone()
        .ok_or_else(|| internal("a dataset's service without its dataset"))?;
    let view = View::of(context);
    let rights = shapes::in_data::Rights {
        writable: context.writable.as_ref(),
        deletable: context.deletable.as_ref(),
    };
    if reading {
        let refused = if read_only {
            Some("The dataset is read-only".to_owned())
        } else {
            may_write_as(state, request, context).err().map(|e| e.1)
        };
        return shapes::in_data::read(&entry, params, &view, &rights, refused.as_deref());
    }
    if read_only {
        return Err(HttpError(405, "The dataset is read-only".to_owned()));
    }
    may_write_as(state, request, context)?;
    let body = read_body(request, state.options.max_body)?;
    shapes::in_data::change(
        state,
        &entry,
        params,
        &view,
        &rights,
        request_header(request, "If-Match"),
        &body,
        &|| within_quota(context),
    )
}

/// `POST /{ds}/shacl` (#829), Fuseki's SHACL service: validates graph `graph` (`default`,
/// the default; `union`, all graphs; or a graph's IRI) against the shapes of the body, in any
/// RDF format by its Content-Type (Turtle without one), or only node `target`, and answers the
/// W3C validation report in the format asked for (Turtle by default).
fn shacl_service(
    state: &State,
    request: &mut Request,
    params: &Params,
    method: &Method,
    context: &mut Context,
    engine: &Engine,
) -> Result<Reply, HttpError> {
    use tripletrail::oxigraph::model::{GraphNameRef, NamedNode, Term};
    if *method != Method::Post {
        return Err(HttpError(
            405,
            "The SHACL service takes the shapes by POST".to_owned(),
        ));
    }
    context.operation = Some(Operation::Read);
    // curl's --data-binary without a Content-Type says form data: the shapes are Turtle then.
    let media = content_type(request)
        .filter(|m| {
            !matches!(
                m.as_str(),
                "application/x-www-form-urlencoded" | "application/octet-stream" | "text/plain"
            )
        })
        .unwrap_or_else(|| "text/turtle".to_owned());
    let format = RdfFormat::from_media_type(&media)
        .ok_or_else(|| HttpError(415, format!("Unsupported content type {media}")))?;
    let out = rdf_format(request, params, RdfFormat::Turtle, false)?;
    let iri = |name: &str, value: &str| {
        NamedNode::new(value).map_err(|e| HttpError::bad_request(format!("{name}: {e}")))
    };
    let (graph, union) = match params.get("graph") {
        None | Some("default") => (None, false),
        Some("union") => (None, true),
        Some(g) => (Some(iri("graph", g)?), false),
    };
    if let Some(g) = &graph {
        graph_exists(engine, g)?;
    }
    let focus = params
        .get("target")
        .map(|t| iri("target", t).map(Term::from))
        .transpose()?;
    let body = read_body(request, state.options.max_body)?;
    let asked = params.get("timeout").map(parse_timeout).transpose()?;
    let (engine, _deadline) = with_deadline(engine, context.limits.timeout(asked));
    let shapes = engine.within_limits(|| shapes_graph(format, body.as_bytes()))??;
    let data = graph
        .as_ref()
        .map_or(GraphNameRef::DefaultGraph, |g| g.as_ref().into());
    crate::reason::report_reply(&engine, out, |engine, sink| {
        engine.validate_graph_report(&shapes, data, union, focus.as_ref(), sink)
    })
}

/// The memory a triple of a shapes graph takes, besides its texts: the graph has six indexes, and
/// the compiled shapes come on top.
const SHAPES_TRIPLE: usize = 1024;

/// The shapes graph of a request, counted against the limits it runs in.
fn shapes_graph(
    format: RdfFormat,
    body: &[u8],
) -> Result<tripletrail::oxigraph::model::Graph, HttpError> {
    use tripletrail::oxigraph::model::{Graph, Triple};
    let mut shapes = Graph::new();
    for quad in rdf_body::quads(RdfParser::from_format(format), body) {
        let quad =
            quad.map_err(|e| e.answer(|e| HttpError::bad_request(format!("The shapes: {e}"))))?;
        if !tripletrail::geo::cancel::hold(SHAPES_TRIPLE) {
            break;
        }
        shapes.insert(&Triple::from(quad));
    }
    Ok(shapes)
}

/// A `404` naming the graph when the store does not have it: a misspelt name must not read as a
/// graph without anything to report (#1709).
pub(crate) fn graph_exists(
    engine: &Engine,
    graph: &tripletrail::oxigraph::model::NamedNode,
) -> Result<(), HttpError> {
    if engine.store().contains_named_graph(graph.as_ref())? {
        Ok(())
    } else {
        Err(HttpError(404, format!("No graph {graph}")))
    }
}

pub(crate) fn read_body(request: &mut Request, limit: Option<usize>) -> Result<String, HttpError> {
    String::from_utf8(read_bytes(request, limit)?)
        .map_err(|e| HttpError::bad_request(format!("Unreadable body: {e}")))
}

/// The request body, or 413 once it is longer than `limit` bytes (checked against
/// `Content-Length` first, then while reading, for chunked bodies). A body sent with
/// `Content-Encoding: gzip` is unpacked (#2080), and the limit holds for its unpacked size too.
pub(crate) fn read_bytes(
    request: &mut Request,
    limit: Option<usize>,
) -> Result<Vec<u8>, HttpError> {
    let too_large = |limit: usize| {
        HttpError(
            413,
            format!("The request body is larger than the limit of {limit} bytes"),
        )
    };
    let length = request.body_length();
    let zipped = gzip_encoded(request)? && length != Some(0);
    if let Some(limit) = limit
        && length.is_some_and(|n| n > limit)
    {
        return Err(too_large(limit));
    }
    let unreadable = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::TimedOut => HttpError(408, SLOW_BODY.to_owned()),
        _ => HttpError::bad_request(format!("Unreadable body: {e}")),
    };
    let mut body = Vec::with_capacity(length.unwrap_or(0).min(1 << 24));
    // Another thread may stand in for this one until the body is there; unpacked only then.
    let mut reader = crew::Body::new(request.as_reader());
    let result = match limit {
        Some(limit) => (&mut reader).take(limit as u64 + 1).read_to_end(&mut body),
        None => reader.read_to_end(&mut body),
    };
    drop(reader);
    result.map_err(unreadable)?;
    if let Some(limit) = limit
        && body.len() > limit
    {
        return Err(too_large(limit));
    }
    if !zipped {
        return Ok(body);
    }
    match gunzip(body.as_slice(), limit) {
        Ok(Unzipped::Whole(body)) => Ok(body),
        Ok(Unzipped::Over(limit)) => Err(HttpError(
            413,
            format!("The request body unpacks to more than the limit of {limit} bytes"),
        )),
        Err(e) => Err(HttpError::bad_request(format!(
            "Unreadable body: it is sent with Content-Encoding: gzip, but {e}"
        ))),
    }
}

/// The message of a body that was given up (enterprise #275): the connection ends with it.
const SLOW_BODY: &str = "The request body came too slowly (see --keep-alive-timeout)";

/// Whether the body is gzipped, by its `Content-Encoding`. Any other encoding is a 415: its
/// bytes would only fail to parse, with an error that doesn't say why.
pub(crate) fn gzip_encoded(request: &Request) -> Result<bool, HttpError> {
    let mut gzip = false;
    let headers = request.headers().iter();
    for coding in headers
        .filter(|h| h.field.equiv("Content-Encoding"))
        .flat_map(|h| h.value.as_str().split(','))
        .map(str::trim)
        .filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("identity"))
    {
        let known = coding.eq_ignore_ascii_case("gzip") || coding.eq_ignore_ascii_case("x-gzip");
        if !known || gzip {
            return Err(HttpError(
                415,
                format!(
                    "Content-Encoding: {coding} is not supported{}: send the body gzipped \
                     (Content-Encoding: gzip) or as it is",
                    if known { " twice" } else { "" }
                ),
            ));
        }
        gzip = true;
    }
    Ok(gzip)
}

/// What a gzipped body unpacks to, or the limit that it passes.
enum Unzipped {
    Whole(Vec<u8>),
    Over(usize),
}

/// Unpacks `body` within `limit` bytes, for the packed bytes and the unpacked ones. Without a
/// limit, a body may still not unpack to more than [`UNZIPPED_MAX`] bytes, or
/// [`UNZIPPED_RATIO`] times its own size if that is more: a small one must not fill the memory.
fn gunzip(body: impl Read, limit: Option<usize>) -> std::io::Result<Unzipped> {
    /// Counts the bytes read.
    struct Counted<R>(R, usize);
    impl<R: Read> Read for Counted<R> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(buffer)?;
            self.1 += n;
            Ok(n)
        }
    }
    let mut reader = flate2::read::MultiGzDecoder::new(Counted(body, 0));
    let mut out = Vec::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let n = reader.read(&mut buffer)?;
        let packed = reader.get_ref().1;
        let most = limit.unwrap_or_else(|| UNZIPPED_MAX.max(packed.saturating_mul(UNZIPPED_RATIO)));
        if out.len() + n > most || limit.is_some_and(|l| packed > l.saturating_add(1 << 16)) {
            return Ok(Unzipped::Over(most));
        }
        if n == 0 {
            return Ok(Unzipped::Whole(out));
        }
        out.extend_from_slice(&buffer[..n]);
    }
}

/// The bytes that a gzipped body may unpack to when no limit is set (see [`gunzip`]).
pub(crate) const UNZIPPED_MAX: usize = 256 << 20;

/// How many times its size a gzipped body may unpack to past [`UNZIPPED_MAX`]: RDF text packs
/// to between a tenth and a fiftieth.
pub(crate) const UNZIPPED_RATIO: usize = 100;

/// A view of the store without what the caller's row rules hide (#202), when they apply:
/// compiled within the dataset's query timeout, as a query would be.
fn row_view(
    engine: &Engine,
    context: &Context,
) -> Result<Option<tripletrail::store::Snapshot>, HttpError> {
    let Some(rules) = &context.row_rules else {
        return Ok(None);
    };
    let (engine, _deadline) = with_deadline(engine, context.limits.timeout(None));
    Ok(Some(engine.row_view(rules)?))
}

/// `engine` with the query memory of a request that asked for `asked` bytes (#189), at most
/// the dataset's.
fn with_query_memory(engine: Engine, limits: &limits::Limits, asked: Option<u64>) -> Engine {
    match limits.query_memory(asked) {
        Some(bytes) => engine.with_query_memory(usize::try_from(bytes).unwrap_or(usize::MAX)),
        None => engine,
    }
}

/// `engine` for a query that stops after `timeout`, or when the client of the request this
/// thread answers goes away (ent#251), while the [`Deadline`] is kept.
pub(crate) fn with_deadline(engine: &Engine, timeout: Option<Duration>) -> (Engine, Deadline) {
    let request = stop::current();
    if timeout.is_none() && request.is_none() {
        return (engine.clone(), Deadline::NONE);
    }
    // Its own token, cancelled too with the request's (#878).
    let (engine, token) = engine.with_child_cancellation();
    let deadline = match timeout {
        Some(timeout) => Deadline::after(timeout, token.clone()),
        None => Deadline::NONE,
    };
    (engine, deadline.or_end_of(request.map(|r| r.join(token))))
}

/// Media types from an `Accept` header, best first (by `q`, then order, with CSV and TSV after
/// the others of their weight).
fn accepted(request: &Request) -> Vec<String> {
    let Some(accept) = request_header(request, "Accept") else {
        return Vec::new();
    };
    let mut types: Vec<(f32, usize, String)> = accept
        .split(',')
        .enumerate()
        .filter_map(|(i, item)| {
            let mut parts = item.split(';');
            let media = parts.next()?.trim().to_ascii_lowercase();
            let q = parts
                .filter_map(|p| p.trim().strip_prefix("q="))
                .find_map(|q| q.parse::<f32>().ok())
                .unwrap_or(1.0);
            (q > 0.0 && !media.is_empty()).then_some((q, i, media))
        })
        .collect();
    // Among equals, CSV and TSV come last: they drop datatypes and language tags, and RDF4J's
    // clients list text/csv first with JSON and XML at the same weight.
    let lossy = |m: &str| matches!(m, "text/csv" | "text/tab-separated-values");
    types.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then(lossy(&a.2).cmp(&lossy(&b.2)))
            .then(a.1.cmp(&b.1))
    });
    types.into_iter().map(|(_, _, m)| m).collect()
}

/// The results format: `format`/`output` parameter, else the `Accept` header, else JSON.
fn results_format(request: &Request, params: &Params) -> Result<QueryResultsFormat, HttpError> {
    if let Some(f) = params.get("format").or_else(|| params.get("output")) {
        return match f.to_ascii_lowercase().as_str() {
            "json" => Ok(QueryResultsFormat::Json),
            "xml" => Ok(QueryResultsFormat::Xml),
            "csv" => Ok(QueryResultsFormat::Csv),
            "tsv" => Ok(QueryResultsFormat::Tsv),
            other => QueryResultsFormat::from_media_type(other)
                .ok_or_else(|| HttpError(406, format!("Unsupported results format {f}"))),
        };
    }
    let types = accepted(request);
    if types.is_empty() {
        return Ok(QueryResultsFormat::Json);
    }
    for t in &types {
        if let Some(f) = QueryResultsFormat::from_media_type(t) {
            return Ok(f);
        }
        match t.as_str() {
            "*/*" | "application/*" | "application/json" => return Ok(QueryResultsFormat::Json),
            "text/*" | "text/plain" => return Ok(QueryResultsFormat::Tsv),
            _ => {}
        }
    }
    if refuses_others(request) {
        return Err(HttpError(
            406,
            format!("No supported results format in {}", types.join(", ")),
        ));
    }
    Ok(QueryResultsFormat::Json)
}

/// Whether `Accept` refuses every type it does not name (`*/*;q=0`). Without that, a client
/// that names only types the server does not write gets the default one, as on Fuseki (#2078):
/// what a library sends by itself is often not in its user's hands.
fn refuses_others(request: &Request) -> bool {
    request_header(request, "Accept").is_some_and(|accept| {
        accept.split(',').any(|item| {
            let mut parts = item.split(';').map(str::trim);
            parts.next() == Some("*/*")
                && parts
                    .filter_map(|p| p.strip_prefix("q="))
                    .any(|q| q.parse::<f32>().is_ok_and(|q| q == 0.0))
        })
    })
}

/// Whether the request asks for `SELECT` results as a text table (#2078): `output=text`, or
/// `text/plain` before the other formats of `Accept`.
fn wants_text_results(request: &Request, params: &Params) -> bool {
    match params.get("format").or_else(|| params.get("output")) {
        Some(f) => matches!(f.to_ascii_lowercase().as_str(), "text" | "text/plain"),
        None => accepted(request)
            .iter()
            .find(|t| {
                matches!(
                    t.as_str(),
                    "text/plain" | "*/*" | "application/*" | "text/*" | "application/json"
                ) || QueryResultsFormat::from_media_type(t).is_some()
            })
            .is_some_and(|t| t == "text/plain"),
    }
}

/// The GeoParquet media type: `SELECT` results as a GeoParquet file.
#[cfg(feature = "geoparquet")]
const PARQUET: &str = "application/vnd.apache.parquet";

/// Whether the request asks for `SELECT` results as GeoParquet (`format=parquet`, or the
/// Parquet media type first in `Accept`).
#[cfg(feature = "geoparquet")]
fn wants_geoparquet(request: &Request, params: &Params) -> bool {
    match params.get("format").or_else(|| params.get("output")) {
        Some(f) => matches!(
            f.to_ascii_lowercase().as_str(),
            "parquet" | "geoparquet" | PARQUET
        ),
        None => accepted(request).first().is_some_and(|t| t == PARQUET),
    }
}

#[cfg(not(feature = "geoparquet"))]
fn wants_geoparquet(_: &Request, _: &Params) -> bool {
    false
}

/// SELECT results as Jena's Thrift or Protobuf (#831), when `?format=` or the first type of
/// `Accept` asks for them.
fn wants_binary_results(request: &Request, params: &Params) -> Option<jena_binary::Encoding> {
    use jena_binary::Encoding;
    let by_name = |f: &str| match f {
        "thrift" | jena_binary::RESULTS_THRIFT => Some(Encoding::Thrift),
        "protobuf" | jena_binary::RESULTS_PROTOBUF => Some(Encoding::Protobuf),
        _ => None,
    };
    match params.get("format").or_else(|| params.get("output")) {
        Some(f) => by_name(&f.to_ascii_lowercase()),
        None => accepted(request).first().and_then(|t| by_name(t)),
    }
}

/// Streams SELECT rows as Thrift or Protobuf.
struct BinaryResults<W: std::io::Write> {
    writer: jena_binary::ResultsWriter,
    variables: Vec<tripletrail::oxigraph::model::Variable>,
    out: W,
}

impl<W: std::io::Write> BinaryResults<W> {
    fn start(
        encoding: jena_binary::Encoding,
        variables: Vec<tripletrail::oxigraph::model::Variable>,
        mut out: W,
    ) -> std::io::Result<Self> {
        let mut writer = jena_binary::ResultsWriter::new(encoding, &variables);
        out.write_all(&std::mem::take(&mut writer.out))?;
        Ok(Self {
            writer,
            variables,
            out,
        })
    }

    fn serialize(
        &mut self,
        row: &tripletrail::oxigraph::sparql::QuerySolution,
    ) -> std::io::Result<()> {
        let values: Vec<_> = self.variables.iter().map(|v| row.get(v)).collect();
        self.writer.row(&values).map_err(std::io::Error::other)?;
        self.out.write_all(&std::mem::take(&mut self.writer.out))
    }

    fn finish(mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// An RDF format for a graph: `format`/`output` parameter, else `Accept`, else `default`.
fn rdf_format(
    request: &Request,
    params: &Params,
    default: RdfFormat,
    quads: bool,
) -> Result<RdfFormat, HttpError> {
    if let Some(f) = params.get("format").or_else(|| params.get("output")) {
        let format = match f.to_ascii_lowercase().as_str() {
            "turtle" | "ttl" => Some(RdfFormat::Turtle),
            "nt" | "ntriples" | "n-triples" => Some(RdfFormat::NTriples),
            "nq" | "nquads" | "n-quads" => Some(RdfFormat::NQuads),
            "trig" => Some(RdfFormat::TriG),
            "xml" | "rdfxml" | "rdf/xml" => Some(RdfFormat::RdfXml),
            "jsonld" | "json-ld" => RdfFormat::from_extension("jsonld"),
            // A SELECT's text table (#2078); a graph's text is Turtle, as on Fuseki.
            "text" => Some(RdfFormat::Turtle),
            other => RdfFormat::from_media_type(other),
        };
        return format.ok_or_else(|| HttpError(406, format!("Unsupported RDF format {f}")));
    }
    let types = accepted(request);
    if types.is_empty() {
        return Ok(default);
    }
    for t in &types {
        // A client that asks for `application/json` means a SELECT's results: one graph is
        // answered in the next format it names (#1767).
        if t == "application/json" && !quads {
            continue;
        }
        if let Some(f) = RdfFormat::from_media_type(t) {
            return Ok(f);
        }
        if matches!(t.as_str(), "*/*" | "text/*" | "application/*") {
            return Ok(default);
        }
    }
    if refuses_others(request) {
        return Err(HttpError(
            406,
            format!("No supported RDF format in {}", types.join(", ")),
        ));
    }
    Ok(default)
}

/// [`rdf_format`], with RDF/JSON and TriX (#831) too: for the Graph Store and the results
/// of CONSTRUCT and DESCRIBE.
fn graph_format(
    request: &Request,
    params: &Params,
    default: RdfFormat,
    quads: bool,
) -> Result<rdf_formats::Format, HttpError> {
    use rdf_formats::Format;
    if let Some(f) = params.get("format").or_else(|| params.get("output")) {
        if let Some(extra) = Format::from_name(f).or_else(|| match Format::from_media_type(f) {
            Some(Format::Rdf(_)) | None => None,
            extra => extra,
        }) {
            return Ok(extra);
        }
        return rdf_format(request, params, default, quads).map(Format::Rdf);
    }
    for t in &accepted(request) {
        match Format::from_media_type(t) {
            Some(Format::Rdf(_)) => break,
            Some(extra) => return Ok(extra),
            None if matches!(t.as_str(), "*/*" | "text/*" | "application/*") => break,
            None => {}
        }
    }
    rdf_format(request, params, default, quads).map(Format::Rdf)
}

/// How many rows a query may answer (#189), and what happens past that.
#[derive(Clone, Copy, Debug, Default)]
struct RowBudget {
    /// `None`: no limit, and the rows stream as they are evaluated.
    max: Option<usize>,
    /// Answer the first `max` rows (with `X-Result-Incomplete`) instead of refusing.
    partial: bool,
}

impl RowBudget {
    /// The `max-rows` parameter, capped by the server's limit, and `partial`.
    pub(crate) fn of(params: &Params, limit: Option<usize>) -> Result<Self, HttpError> {
        let asked = params
            .get("max-rows")
            .map(|v| {
                v.trim()
                    .parse::<usize>()
                    .map_err(|_| HttpError::bad_request(format!("Invalid max-rows {v}")))
            })
            .transpose()?;
        let max = match (asked, limit) {
            (Some(a), Some(l)) => Some(a.min(l)),
            (a, l) => a.or(l),
        };
        let partial = params
            .get("partial")
            .is_some_and(|v| matches!(v, "" | "true" | "1"));
        Ok(Self { max, partial })
    }

    /// Reads up to `max + 1` rows of `rows` (all of them without a budget is not done here:
    /// the caller streams). `Ok((rows, cut))`: the rows to answer, and whether some were left
    /// out (`partial`); an error when there are more and `partial` is off.
    fn take<T, E>(
        self,
        max: usize,
        rows: impl Iterator<Item = Result<T, E>>,
    ) -> Result<(Vec<T>, bool), HttpError>
    where
        tripletrail::Error: From<E>,
    {
        let mut kept = Vec::new();
        for row in rows {
            let row = row.map_err(|e| HttpError::from(tripletrail::Error::from(e)))?;
            if kept.len() == max {
                if self.partial {
                    return Ok((kept, true));
                }
                return Err(HttpError(
                    413,
                    format!(
                        "The result has more than {max} rows, the most this server answers; \
                         add a LIMIT, or ask for the first {max} with partial=true"
                    ),
                ));
            }
            kept.push(row);
        }
        Ok((kept, false))
    }
}

fn run_query(
    engine: &Engine,
    query: &str,
    request: &Request,
    params: &Params,
    timeout: Option<Duration>,
    budget: RowBudget,
    options: tripletrail::QueryOptions,
) -> Result<Reply, HttpError> {
    // Results iterate on the thread that evaluated them: this one, which sends the body.
    let geoparquet = wants_geoparquet(request, params);
    #[cfg(not(feature = "geoparquet"))]
    let _ = geoparquet;
    let results_format = results_format(request, params);
    let graph_format = graph_format(request, params, RdfFormat::Turtle, false);
    let text = wants_text_results(request, params);
    let (engine, deadline) = with_deadline(engine, timeout);
    // A caller who reads only some graphs (#203) is not told whether the cache answered: a
    // miss after a hit would tell that a write happened, in graphs it may not read too.
    let limited = options.readable.is_some();
    let mixed = Arc::new(tripletrail::geo::MixedCrs::default());
    let noting = Some(Arc::clone(&mixed));
    let prepare = || {
        tripletrail::geo::noting_mixed_crs(noting.clone(), || {
            engine
                .query_with_cache_status(query, options)
                .map_err(HttpError::from)
        })
    };
    #[cfg(feature = "otel")]
    let (results, cache) = otel::step("sparql.prepare", prepare)?;
    #[cfg(not(feature = "otel"))]
    let (results, cache) = prepare()?;
    let ends = Ends {
        engine: engine.clone(),
        _deadline: deadline,
    };
    let mut cut = false;
    let mut warnings = Vec::new();
    // The first rows are evaluated before answering (the rest while the body is sent).
    let evaluate = || -> Result<(&'static str, Body, Option<usize>), HttpError> {
        Ok(match results {
            QueryResults::Boolean(value) => {
                let mut data = Vec::new();
                let media = if text {
                    writeln!(data, "{value}")?;
                    text_results::TEXT
                } else {
                    let format = results_format?;
                    // Jena's CSV answer to an ASK is a table of one value (#2078).
                    if format == QueryResultsFormat::Csv {
                        write!(data, "_askResult\r\n{value}\r\n")?;
                    } else {
                        QueryResultsSerializer::from_format(format)
                            .serialize_boolean_to_writer(&mut data, value)?;
                    }
                    format.media_type()
                };
                let length = data.len();
                (media, Box::new(std::io::Cursor::new(data)), Some(length))
            }
            #[cfg(feature = "geoparquet")]
            QueryResults::Solutions(solutions) if geoparquet => {
                // Columns are typed from all their values: the rows are read first.
                let names: Vec<String> = solutions
                    .variables()
                    .iter()
                    .map(|v| v.as_str().to_owned())
                    .collect();
                let solutions = engine.rows_to_keep(solutions);
                let rows = match budget.max {
                    Some(max) => {
                        let (rows, over) = budget.take(max, solutions)?;
                        cut = over;
                        rows
                    }
                    None => solutions
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(tripletrail::Error::from)?,
                };
                // Written in full before answering, so an error becomes the status.
                let mut file = Vec::new();
                let stats = tripletrail::geoparquet::write_geoparquet(
                    &names,
                    &rows,
                    &mut file,
                    &tripletrail::geoparquet::ExportOptions::default(),
                )?;
                warnings = stats.warnings;
                let length = file.len();
                (PARQUET, Box::new(std::io::Cursor::new(file)), Some(length))
            }
            QueryResults::Solutions(mut solutions) => {
                let binary = wants_binary_results(request, params);
                // These are not among the formats `results_format` knows.
                let format = if text || binary.is_some() {
                    QueryResultsFormat::Json
                } else {
                    results_format?
                };
                let variables = solutions.variables().to_vec();
                // An answer on term ids (#11) is written from its ids, each term once.
                if budget.max.is_none()
                    && binary.is_none()
                    && !text
                    && let Some(answer) = solutions
                        .attachment()
                        .and_then(|a| Arc::clone(a).downcast::<tripletrail::IdSolutions>().ok())
                {
                    let sink = Sink::default();
                    if let Some(writer) = id_results::IdResultsWriter::start(
                        sink.clone(),
                        Arc::clone(&answer),
                        format,
                    )? {
                        // Rows in batches, each written in parallel chunks (#722).
                        let n = answer.len();
                        let batch = writer.batch();
                        let batches = (0..n)
                            .step_by(batch)
                            .map(move |s| Ok(s..(s + batch).min(n)));
                        let (body, length) = Pulled::start(
                            sink,
                            batches,
                            writer,
                            |w, r: &std::ops::Range<usize>| w.rows(r.clone()),
                            |w| w.finish(),
                            ends,
                        )?;
                        return Ok((format.media_type(), body, length));
                    }
                }
                // With a budget, the rows (at most one more than it) are evaluated before
                // answering, so going over it is a status, not a cut body. Without one, the rows
                // of the first chunk are, so an error (a timeout of an aggregate, say) still
                // becomes the status.
                let head = match budget.max {
                    Some(max) => {
                        let (rows, over) = budget.take(max, &mut solutions)?;
                        cut = over;
                        rows
                    }
                    None => Vec::new(),
                };
                let rest = budget
                    .max
                    .is_none()
                    .then_some(solutions)
                    .into_iter()
                    .flatten()
                    .map(|s| s.map_err(std::io::Error::other));
                let rows = head.into_iter().map(Ok).chain(rest);
                let sink = Sink::default();
                if text {
                    let (body, length) = Pulled::start(
                        sink.clone(),
                        rows,
                        text_results::TextResults::start(variables, sink),
                        |s, row| s.serialize(row),
                        |s| s.finish(),
                        ends,
                    )?;
                    return Ok((text_results::TEXT, body, length));
                }
                if let Some(encoding) = binary {
                    let serializer = BinaryResults::start(encoding, variables, sink.clone())?;
                    let (body, length) = Pulled::start(
                        sink,
                        rows,
                        serializer,
                        |s, row| s.serialize(row),
                        |s| s.finish(),
                        ends,
                    )?;
                    let media = match encoding {
                        jena_binary::Encoding::Thrift => jena_binary::RESULTS_THRIFT,
                        jena_binary::Encoding::Protobuf => jena_binary::RESULTS_PROTOBUF,
                    };
                    return Ok((media, body, length));
                }
                let (body, length) = if format == QueryResultsFormat::Json {
                    // Large results: see `json_results`.
                    let serializer =
                        json_results::JsonSolutionsWriter::start(sink.clone(), &variables)?;
                    Pulled::start(
                        sink,
                        rows,
                        serializer,
                        |s, row| s.serialize(row),
                        |s| s.finish().map(drop),
                        ends,
                    )?
                } else {
                    let serializer = QueryResultsSerializer::from_format(format)
                        .serialize_solutions_to_writer(sink.clone(), variables)?;
                    Pulled::start(
                        sink,
                        rows,
                        serializer,
                        |s, row| s.serialize(row),
                        |s| s.finish().map(drop),
                        ends,
                    )?
                };
                (format.media_type(), body, length)
            }
            QueryResults::Graph(mut triples) => {
                let format = graph_format?;
                let head = match budget.max {
                    Some(max) => {
                        let (rows, over) = budget.take(max, &mut triples)?;
                        cut = over;
                        rows
                    }
                    None => Vec::new(),
                };
                let rest = budget
                    .max
                    .is_none()
                    .then_some(triples)
                    .into_iter()
                    .flatten()
                    .map(|t| t.map_err(std::io::Error::other));
                let sink = Sink::default();
                let serializer = rdf_formats::QuadWriter::new(format, sink.clone())
                    .counted_by(engine.held_rows());
                let (body, length) = Pulled::start(
                    sink,
                    head.into_iter().map(Ok).chain(rest),
                    serializer,
                    |s, triple| s.serialize_triple(triple),
                    |s| s.finish().map(drop),
                    ends,
                )?;
                (format.media_type(), body, length)
            }
        })
    };
    let evaluate = || tripletrail::geo::noting_mixed_crs(noting.clone(), evaluate);
    #[cfg(feature = "otel")]
    let (content_type, body, length) = otel::step("sparql.evaluate", evaluate)?;
    #[cfg(not(feature = "otel"))]
    let (content_type, body, length) = evaluate()?;
    // Whether the result cache answered (HIT), evaluated and kept it (MISS) or does not
    // cache this query (BYPASS).
    let mut headers = Vec::new();
    if !limited {
        headers.push(("X-Cache", cache.as_str().to_owned()));
    }
    if cut {
        headers.push((
            "X-Result-Incomplete",
            format!("max-rows={}", budget.max.unwrap_or_default()),
        ));
    }
    // What was evaluated before answering, which is all of an empty or a small answer.
    warnings.extend(mixed.warning());
    headers.extend(warning_header("query", &warnings));
    Ok(Reply {
        status: 200,
        content_type: Some(content_type.to_owned()),
        body,
        length,
        headers,
    })
}

/// Bytes a serializer writes, for [`Pulled`] to hand out: in parts, so that a part written
/// whole elsewhere (the chunks of [`id_results`]) is handed on without a copy (#722).
#[derive(Clone, Default)]
struct Sink(Rc<RefCell<SinkParts>>);

#[derive(Default)]
struct SinkParts {
    parts: std::collections::VecDeque<Vec<u8>>,
    /// The bytes of `parts`.
    len: usize,
}

/// A part of a [`Sink`] small writes go on adding to.
const SINK_PART: usize = 64 * 1024;

impl Sink {
    fn len(&self) -> usize {
        self.0.borrow().len
    }

    /// Every byte, in one buffer.
    fn take(&self) -> Vec<u8> {
        let mut p = self.0.borrow_mut();
        p.len = 0;
        let mut parts = std::mem::take(&mut p.parts);
        if parts.len() == 1 {
            return parts.pop_front().unwrap_or_default();
        }
        parts.into_iter().flatten().collect()
    }
}

impl Write for Sink {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let mut p = self.0.borrow_mut();
        p.len += data.len();
        match p.parts.back_mut() {
            Some(last) if last.len() < SINK_PART => last.extend_from_slice(data),
            _ => p.parts.push_back(data.to_vec()),
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl id_results::Parts for Sink {
    fn put(&mut self, part: Vec<u8>) -> std::io::Result<()> {
        let mut p = self.0.borrow_mut();
        p.len += part.len();
        p.parts.push_back(part);
        Ok(())
    }
}

/// A response body serialized from query results while it is being sent, on the thread
/// sending it (#186): results iterate on the thread that evaluated them, and running the
/// query on another thread cost two thread switches and a pipe per query.
struct Pulled {
    sink: Sink,
    /// Bytes of `sink` already read.
    read: usize,
    /// Serializes the next rows into `sink`; `false` once the body is complete.
    next: Option<Box<dyn FnMut() -> std::io::Result<bool>>>,
    ends: Ends,
}

/// When a body stops before it is whole: the query's timeout runs, and its client is watched,
/// until the body is sent.
struct Ends {
    engine: Engine,
    _deadline: Deadline,
}

/// Bytes a [`Pulled`] serializes at a time.
const PULLED_CHUNK: usize = 64 * 1024;

impl Pulled {
    /// Serializes the first chunk, so that an error in it becomes the response status, and
    /// the body with its length when the whole result fits in it.
    fn start<T: 'static, S: 'static>(
        sink: Sink,
        rows: impl Iterator<Item = std::io::Result<T>> + 'static,
        serializer: S,
        mut write: impl FnMut(&mut S, &T) -> std::io::Result<()> + 'static,
        finish: impl FnOnce(S) -> std::io::Result<()> + 'static,
        ends: Ends,
    ) -> Result<(Body, Option<usize>), HttpError> {
        let mut state = Some((rows, serializer, finish));
        let chunk = sink.clone();
        let mut next = move || -> std::io::Result<bool> {
            let Some((rows, serializer, _)) = &mut state else {
                return Ok(false);
            };
            while chunk.len() < PULLED_CHUNK {
                match rows.next() {
                    Some(row) => write(serializer, &row?)?,
                    None => {
                        let Some((_, serializer, finish)) = state.take() else {
                            return Ok(false);
                        };
                        finish(serializer)?;
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        };
        if !next().map_err(io_to_http)? {
            let data = sink.take();
            let length = data.len();
            return Ok((Box::new(std::io::Cursor::new(data)), Some(length)));
        }
        let body = Self {
            sink,
            read: 0,
            next: Some(Box::new(next)),
            ends,
        };
        Ok((Box::new(body), None))
    }
}

impl Read for Pulled {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        loop {
            {
                let mut p = self.sink.0.borrow_mut();
                if let Some(data) = p.parts.front() {
                    if self.read < data.len() {
                        let n = out.len().min(data.len() - self.read);
                        out[..n].copy_from_slice(&data[self.read..self.read + n]);
                        self.read += n;
                        p.len -= n;
                        return Ok(n);
                    }
                    p.parts.pop_front();
                    self.read = 0;
                    continue;
                }
            }
            self.read = 0;
            let Some(next) = &mut self.next else {
                return Ok(0);
            };
            // Asked here too: rows that were all found before the answer began come without
            // the query being asked again, and a client may take them slowly.
            if self.ends.engine.is_cancelled() {
                self.next = None;
                return Err(std::io::Error::other(
                    tripletrail::oxigraph::sparql::QueryEvaluationError::Cancelled,
                ));
            }
            // An error (a timeout, say) fails the body: the patched tiny_http then sends no
            // last chunk and closes the connection (#549), so a client sees a cut result, also
            // in CSV or N-Triples where a shorter body would read as a whole one.
            match next() {
                Ok(true) => {}
                Ok(false) => self.next = None,
                Err(e) => {
                    self.next = None;
                    return Err(std::io::Error::other(e));
                }
            }
        }
    }
}

/// An error from serializing results: the query's own error when evaluating the rows failed.
fn io_to_http(e: std::io::Error) -> HttpError {
    match e.downcast::<tripletrail::oxigraph::sparql::QueryEvaluationError>() {
        Ok(e) => tripletrail::Error::from(e).into(),
        // What a serializer refuses: the data has no form in the format asked for.
        Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => HttpError(
            406,
            format!("{e}. Ask for another format, such as Turtle or N-Triples"),
        ),
        Err(e) => e.into(),
    }
}

/// The graph a Graph Store Protocol request is about: `Some(graph)`, or `None` for the
/// whole dataset.
pub(crate) fn target_graph(params: &Params) -> Result<Option<GraphName>, HttpError> {
    if let Some(iri) = params.get("graph") {
        if iri == "default" {
            return Ok(Some(GraphName::DefaultGraph));
        }
        let node = NamedNode::new(iri)
            .map_err(|e| HttpError::bad_request(format!("Invalid graph IRI {iri}: {e}")))?;
        return Ok(Some(node.into()));
    }
    Ok(params.has("default").then_some(GraphName::DefaultGraph))
}

/// The parts of a Graph Store Protocol body: a form upload (multipart/form-data) may hold
/// several files, each giving its format by its Content-Type or its file name.
/// The parts of an upload, each in a format Oxigraph's parsers read: RDF/JSON and TriX
/// (#831) are handed on as N-Quads.
/// An upload's part: its format and its text.
type Part<'a> = (RdfFormat, std::borrow::Cow<'a, [u8]>);

/// The longest N-Quads text an uploaded `.rete` file may decode to (#505): 32 times
/// `--max-upload` when that is set, and 1 GiB at most.
fn rete_text_limit(max_upload: Option<usize>) -> usize {
    const MAX: usize = 1 << 30;
    max_upload.map_or(MAX, |m| m.saturating_mul(32).min(MAX))
}

fn upload_parts<'a>(
    request: &Request,
    body: &'a [u8],
    max_upload: Option<usize>,
) -> Result<Vec<Part<'a>>, HttpError> {
    let media =
        content_type(request).ok_or_else(|| HttpError(415, "Missing Content-Type".to_owned()))?;
    let parts = if media == "multipart/form-data" {
        let boundary = request_header(request, "Content-Type")
            .and_then(boundary)
            .ok_or_else(|| HttpError::bad_request("multipart/form-data without a boundary"))?;
        multipart(body, boundary)?
    } else if rete::is_rete(body) {
        vec![(None, body)]
    } else {
        let format = rdf_formats::Format::from_media_type(&media)
            .ok_or_else(|| HttpError(415, format!("Unsupported content type {media}")))?;
        vec![(Some(format), body)]
    };
    read_parts(parts, rete_text_limit(max_upload))
}

/// Each part as the text of an RDF format; the N-Quads text of all `.rete` parts together is
/// at most `budget` bytes (#505).
fn read_parts<'a>(parts: Vec<FormPart<'a>>, budget: usize) -> Result<Vec<Part<'a>>, HttpError> {
    let mut left = budget;
    let mut out = Vec::with_capacity(parts.len());
    for (format, part) in parts {
        out.push(match format {
            // A .rete file (#505) is known by its magic, whatever its Content-Type says.
            _ if rete::is_rete(part) => {
                let nquads = rete::nquads_of(part, left).map_err(|e| match e {
                    rete::Upload::TooLarge(_) => HttpError(
                        413,
                        format!(
                            "The N-Quads text of the .rete files is larger than the limit of \
                             {budget} bytes; load them with tripletrail load"
                        ),
                    ),
                    rete::Upload::Bad(e) => HttpError::bad_request(e),
                })?;
                left -= nquads.len();
                (RdfFormat::NQuads, std::borrow::Cow::Owned(nquads))
            }
            Some(format) => {
                rdf_formats::as_oxigraph(format, part).map_err(HttpError::bad_request)?
            }
            None => {
                return Err(HttpError::bad_request(
                    "multipart/form-data: a part of an unknown RDF format",
                ));
            }
        });
    }
    Ok(out)
}

/// A parser of a Graph Store request's body: its relative IRIs are resolved against `?base=`
/// (#2254), else against the IRI of the graph it goes to, as the protocol says.
fn graph_store_parser(
    format: RdfFormat,
    params: &Params,
    graph: Option<&GraphName>,
) -> Result<RdfParser, HttpError> {
    let parser = RdfParser::from_format(format);
    let base = match (params.get("base").filter(|b| !b.is_empty()), graph) {
        (Some(base), _) => base,
        (None, Some(GraphName::NamedNode(n))) => n.as_str(),
        _ => return Ok(parser),
    };
    parser
        .with_base_iri(base)
        .map_err(|e| HttpError::bad_request(format!("The base address <{base}>: {e}")))
}

/// The answer to a Graph Store request whose body can't be read.
fn unreadable(error: &impl std::fmt::Display) -> HttpError {
    HttpError::bad_request(rdf_formats::read_error(error, "?base="))
}

/// Graph Store Protocol writes under row rules (#202): they name one graph, `PUT` and
/// `DELETE` remove only the quads the caller sees of it, and all of it goes through the checks
/// of updates under row rules ([`Engine::write_graph_rows`]). A graph with nothing visible in
/// it is absent: `DELETE` answers 404, and a write to it 201.
#[allow(clippy::too_many_arguments)]
fn graph_store_rows(
    engine: &Engine,
    request: &mut Request,
    method: &Method,
    params: &Params,
    max_upload: Option<usize>,
    target: Option<GraphName>,
    view: tripletrail::store::Snapshot,
    rules: &tripletrail::RowRules,
    refusal: &on_violation::Refusal,
) -> Result<Reply, HttpError> {
    let Some(graph) = target else {
        return Err(HttpError(
            403,
            "Row-level rules limit what you see of this dataset: name one graph with ?graph= \
             or ?default"
                .to_owned(),
        ));
    };
    let visible = graph.is_default_graph()
        || view
            .quads_for_pattern(None, None, None, Some(graph.as_ref()))
            .next()
            .is_some();
    match method {
        Method::Put | Method::Post => {
            let body = read_bytes(request, max_upload)?;
            let mut quads = Vec::new();
            for (format, part) in upload_parts(request, &body, max_upload)? {
                let parser = graph_store_parser(format, params, Some(&graph))?.rename_blank_nodes();
                for quad in rdf_body::quads(parser.with_default_graph(graph.clone()), &part) {
                    let quad = quad.map_err(|e| e.answer(|e| unreadable(&e)))?;
                    if quad.graph_name != graph {
                        return Err(HttpError(
                            403,
                            format!("You may not write the graph {}", quad.graph_name),
                        ));
                    }
                    quads.push(quad);
                }
            }
            let clear = (*method == Method::Put).then(|| graph.clone());
            if let Err(e) = engine.write_graph_rows(rules, clear, quads) {
                return refusal.answer(e);
            }
            Ok(Reply::empty(if visible { 204 } else { 201 }))
        }
        Method::Delete => {
            if !visible {
                return Err(HttpError(404, format!("No graph {graph}")));
            }
            if let Err(e) = engine.write_graph_rows(rules, Some(graph), Vec::new()) {
                return refusal.answer(e);
            }
            Ok(Reply::empty(204))
        }
        other => Err(HttpError(405, format!("{other} is not allowed here"))),
    }
}

/// Graph Store uploads of at most this many quads are written as one transaction, which keeps
/// the spatial index and cached counts (#702); larger ones are bulk-loaded.
const SMALL_UPLOAD: usize = 100_000;

/// A `PUT` of at most this many quads that replaces a graph holding quads on the tripletrail
/// store is one transaction too: it writes only the quads that change, so the map's facet
/// index is brought up to date from them (#508: one country of RINF is 676,000 quads; with
/// one triple more, 2.4 s instead of 3.3 s, holding 828 MB at its peak instead of 616 MB).
/// Into a new graph, a bulk load is quicker and holds less (676,000 quads: 1.7 s and 355 MB
/// at its peak, against 2.3 s and 557 MB as one transaction).
const SMALL_REPLACE: usize = 1_000_000;

#[allow(clippy::too_many_arguments)]
pub(crate) fn graph_store(
    engine: &Engine,
    request: &mut Request,
    method: &Method,
    params: &Params,
    max_upload: Option<usize>,
    readable: Option<&tripletrail::ReadableGraphs>,
    writable: Option<&tripletrail::ReadableGraphs>,
    deletable: Option<&tripletrail::ReadableGraphs>,
    rows: Option<tripletrail::store::Snapshot>,
    row_rules: Option<&tripletrail::RowRules>,
    refusal: &on_violation::Refusal,
) -> Result<Reply, HttpError> {
    let target = target_graph(params)?;
    // Under row rules (#202) a caller reads a view without what they hide; a named graph with
    // nothing visible in it is absent. Writes come further down.
    let reading = matches!(method, Method::Get | Method::Head);
    let (rows, row_view) = match rows {
        Some(view) if !reading => (None, Some(view)),
        rows => (rows, None),
    };
    if let Some(view) = rows {
        let readable = readable.cloned();
        let may_read = move |g: GraphNameRef<'_>| readable.as_ref().is_none_or(|r| r.contains(g));
        return match target {
            Some(graph) => {
                let visible = may_read(graph.as_ref())
                    && (graph.is_default_graph()
                        || view
                            .quads_for_pattern(None, None, None, Some(graph.as_ref()))
                            .next()
                            .is_some());
                if !visible && !graph.is_default_graph() {
                    return Err(HttpError(404, format!("No graph {graph}")));
                }
                let format = graph_format(request, params, RdfFormat::Turtle, false)?;
                Reply::stream(format.media_type(), move |out| {
                    let mut serializer = rdf_formats::QuadWriter::new(format, out);
                    if visible {
                        for quad in view.quads_for_pattern(None, None, None, Some(graph.as_ref())) {
                            serializer.serialize_triple(quad.as_ref())?;
                        }
                    }
                    serializer.finish()?;
                    Ok(())
                })
            }
            None => {
                let format = graph_format(request, params, RdfFormat::NQuads, true)?;
                if !format.supports_datasets() {
                    return Err(HttpError(406, "The whole dataset needs a quad format (N-Quads, TriG, TriX, binary RDF); add ?default or ?graph=<iri> for one graph".to_owned()));
                }
                Reply::stream(format.media_type(), move |out| {
                    let mut serializer = rdf_formats::QuadWriter::new(format, out);
                    for quad in view.quads_for_pattern(None, None, None, None) {
                        if may_read(quad.graph_name.as_ref()) {
                            serializer.serialize_quad(&quad)?;
                        }
                    }
                    serializer.finish()?;
                    Ok(())
                })
            }
        };
    }
    // With write access to some graphs only (#201), a write names one of them.
    if let Some(writable) = writable
        && !matches!(method, Method::Get | Method::Head)
        && !target
            .as_ref()
            .is_some_and(|g| writable.contains(g.as_ref()))
    {
        return Err(HttpError(
            403,
            match &target {
                Some(g) => format!("You may not write the graph {g}"),
                None => "You may write only some graphs: name one with ?graph=".to_owned(),
            },
        ));
    }
    // Appending (#1520): POST adds to a graph; PUT replaces it and DELETE removes it.
    if let Some(deletable) = deletable
        && !matches!(method, Method::Get | Method::Head | Method::Post)
        && !target
            .as_ref()
            .is_some_and(|g| deletable.contains(g.as_ref()))
    {
        return Err(HttpError(
            403,
            match &target {
                Some(g) => format!("You may only add to the graph {g}: use POST"),
                None => "You may only add to this dataset: use POST".to_owned(),
            },
        ));
    }
    if let Some(view) = row_view {
        let rules = row_rules.ok_or_else(|| {
            HttpError(
                403,
                "Row-level rules limit what you see of this dataset".to_owned(),
            )
        })?;
        return graph_store_rows(
            engine, request, method, params, max_upload, target, view, rules, refusal,
        );
    }
    let store = engine.store();
    // With access to some graphs only (#201), the others look empty, and named ones absent.
    let readable = readable.cloned();
    let may_read = move |g: GraphNameRef<'_>| readable.as_ref().is_none_or(|r| r.contains(g));
    let exists = |g: &GraphName| -> Result<bool, HttpError> {
        Ok(match g {
            GraphName::DefaultGraph => true,
            GraphName::NamedNode(n) => store.contains_named_graph(n)?,
            GraphName::BlankNode(b) => store.contains_named_graph(b)?,
        })
    };
    match method {
        Method::Get | Method::Head => match target {
            Some(graph) => {
                let visible = may_read(graph.as_ref());
                if !exists(&graph)? || (!visible && !graph.is_default_graph()) {
                    return Err(HttpError(404, format!("No graph {graph}")));
                }
                let format = graph_format(request, params, RdfFormat::Turtle, false)?;
                let store = store.clone();
                Reply::stream(format.media_type(), move |out| {
                    let mut serializer = rdf_formats::QuadWriter::new(format, out);
                    let quads = store
                        .quads_for_pattern(None, None, None, Some(graph.as_ref()))
                        .take_while(|_| visible);
                    for quad in quads {
                        let quad = quad.map_err(std::io::Error::other)?;
                        serializer.serialize_triple(quad.as_ref())?;
                    }
                    serializer.finish()?;
                    Ok(())
                })
            }
            None => {
                let format = graph_format(request, params, RdfFormat::NQuads, true)?;
                if !format.supports_datasets() {
                    return Err(HttpError(406, "The whole dataset needs a quad format (N-Quads, TriG, TriX, binary RDF); add ?default or ?graph=<iri> for one graph".to_owned()));
                }
                let store = store.clone();
                Reply::stream(format.media_type(), move |out| {
                    let mut serializer = rdf_formats::QuadWriter::new(format, out);
                    for quad in store.iter() {
                        let quad = quad.map_err(std::io::Error::other)?;
                        if may_read(quad.graph_name.as_ref()) {
                            serializer.serialize_quad(&quad)?;
                        }
                    }
                    serializer.finish()?;
                    Ok(())
                })
            }
        },
        Method::Put | Method::Post => {
            let body = read_bytes(request, max_upload)?;
            let parts = upload_parts(request, &body, max_upload)?;
            let replace = *method == Method::Put;
            let created = match &target {
                Some(g) => !exists(g)?,
                None => false,
            };
            // A graph the caller may not read is not said to be new (#1520): that would tell
            // whether it held anything.
            let shown = if created && target.as_ref().is_some_and(|g| may_read(g.as_ref())) {
                201
            } else {
                204
            };
            // While writes are checked against shapes, a body is one transaction or none
            // (#1659): more than that is refused before the graph is emptied.
            let checked = engine.checks_writes();
            let small_up_to = match &target {
                _ if checked => tripletrail::store::Store::LARGEST_CHECKED_LOAD,
                // A write that a kept entailment refuses leaves the data as it was: the graph
                // is not emptied first, nor the first part of several written.
                _ if engine.kept_entailment().is_some()
                    && (parts.len() > 1
                        || replace
                            && store
                                .quads_for_pattern(
                                    None,
                                    None,
                                    None,
                                    target.as_ref().map(GraphName::as_ref),
                                )
                                .next()
                                .is_some()) =>
                {
                    usize::MAX
                }
                Some(g)
                    if replace
                        && !created
                        && matches!(store, tripletrail::store::Dataset::TripleTrail(_))
                        && store
                            .quads_for_pattern(None, None, None, Some(g.as_ref()))
                            .next()
                            .is_some() =>
                {
                    SMALL_REPLACE
                }
                _ => SMALL_UPLOAD,
            };
            let parser = |format: RdfFormat| -> Result<RdfParser, HttpError> {
                let parser = graph_store_parser(format, params, target.as_ref())?;
                Ok(match target.clone() {
                    Some(graph) => parser.with_default_graph(graph),
                    None => parser,
                })
            };
            // The whole body is parsed before anything changes, so a body with an error
            // leaves the data as it was: PUT does not empty the graph, POST adds nothing.
            // A small body's quads are kept, and written in one transaction (#702).
            let mut small: Option<Vec<tripletrail::oxigraph::model::Quad>> = Some(Vec::new());
            for (format, part) in &parts {
                // Each part's blank nodes are its own, as on Fuseki (#840); a large body is
                // scoped the same way by `Engine::load` below.
                for quad in rdf_body::quads(parser(*format)?.rename_blank_nodes(), part) {
                    let quad = quad.map_err(|e| e.answer(|e| unreadable(&e)))?;
                    // With write access to some graphs only (#201), a quad body may not name
                    // another graph than the target.
                    if writable.is_some() && Some(&quad.graph_name) != target.as_ref() {
                        return Err(HttpError(
                            403,
                            format!("You may not write the graph {}", quad.graph_name),
                        ));
                    }
                    if let Some(quads) = &mut small {
                        if quads.len() < small_up_to {
                            quads.push(quad);
                        } else {
                            small = None;
                        }
                    }
                }
            }
            if let Some(quads) = small {
                let replace = match (&target, replace) {
                    (_, false) => tripletrail::Replace::Nothing,
                    (Some(g), true) => tripletrail::Replace::Graph(g.as_ref()),
                    (None, true) => tripletrail::Replace::All,
                };
                return match engine.write_quads(replace, quads) {
                    Ok(()) => Ok(Reply::empty(shown)),
                    Err(e) => refusal.answer(e),
                };
            }
            if checked {
                return Err(on_violation::too_large());
            }
            if replace {
                match &target {
                    Some(GraphName::DefaultGraph) => {
                        store.clear_graph(GraphNameRef::DefaultGraph)?
                    }
                    Some(GraphName::NamedNode(n)) => store.clear_graph(n)?,
                    Some(GraphName::BlankNode(b)) => store.clear_graph(b)?,
                    None => store.clear()?,
                }
                engine.invalidate();
            }
            for (format, part) in parts {
                engine.load(parser(format)?, &part[..])?;
            }
            Ok(Reply::empty(shown))
        }
        Method::Delete => match target {
            Some(GraphName::DefaultGraph) => {
                let emptied = tripletrail::Replace::Graph(GraphNameRef::DefaultGraph);
                match engine.write_quads(emptied, Vec::new()) {
                    Ok(()) => Ok(Reply::empty(204)),
                    Err(e) => refusal.answer(e),
                }
            }
            Some(GraphName::NamedNode(n)) => {
                if !store.contains_named_graph(&n)? {
                    return Err(HttpError(404, format!("No graph <{}>", n.as_str())));
                }
                if matches!(store, tripletrail::store::Dataset::TripleTrail(_)) {
                    let emptied = tripletrail::Replace::Graph(n.as_ref().into());
                    if let Err(e) = engine.write_quads(emptied, Vec::new()) {
                        return refusal.answer(e);
                    }
                } else {
                    store.remove_named_graph(&NamedOrBlankNode::from(n))?;
                    engine.invalidate();
                }
                Ok(Reply::empty(204))
            }
            _ => Err(HttpError(
                405,
                "DELETE needs ?default or ?graph=<iri>".to_owned(),
            )),
        },
        other => Err(HttpError(405, format!("{other} is not allowed here"))),
    }
}

/// Turns off Nagle's algorithm on the listening socket, which accepted connections inherit.
/// tiny_http writes a response in several pieces; with Nagle's algorithm on, every piece after
/// the first waits for the client to acknowledge the previous one, and clients delay their
/// acknowledgements by up to 40 ms on a kept-alive connection: a response of a few kilobytes
/// then took 40 ms more than the query.
#[cfg(unix)]
fn set_nodelay(listener: &std::net::TcpListener) {
    use std::os::fd::AsRawFd;
    let one: libc::c_int = 1;
    // SAFETY: a valid socket descriptor, and a pointer to an int that lives across the call.
    unsafe {
        libc::setsockopt(
            listener.as_raw_fd(),
            libc::IPPROTO_TCP,
            libc::TCP_NODELAY,
            (&raw const one).cast::<libc::c_void>(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
    }
}

#[cfg(not(unix))]
fn set_nodelay(_listener: &std::net::TcpListener) {}

/// An HTTP client's settings as ureq 2's defaults were (#339): no proxy from the environment,
/// 30 s to connect, at most 5 redirects; the proxy of `--outbound-proxy` when one is set
/// ([`outbound`], #141). The caller adds its own and builds the agent.
#[cfg(any(
    feature = "git",
    feature = "otel",
    feature = "replication",
    feature = "enterprise"
))]
pub(crate) fn http_config() -> ureq3::config::ConfigBuilder<ureq3::typestate::AgentScope> {
    outbound::apply(ureq3::Agent::config_builder())
        .timeout_connect(Some(std::time::Duration::from_secs(30)))
        .max_redirects(5)
}

/// An I/O error as a plain clause: "address already in use", without Rust's " (os error 98)".
pub(crate) fn io_message(e: &std::io::Error) -> String {
    let text = e.to_string();
    let text = match text.rfind(" (os error ") {
        Some(at) if text.ends_with(')') => &text[..at],
        _ => &text,
    };
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::check_dataset_name;

    #[test]
    fn dataset_names_are_one_reachable_path_segment() {
        for ok in ["ds", "rail_v1", "a-b.c", "X9", &"a".repeat(200)] {
            assert!(check_dataset_name(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "$",
            "~",
            ".x",
            "a/b",
            "a b",
            "é",
            "a%2F",
            &"a".repeat(201),
        ] {
            assert!(check_dataset_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_search_during_the_index_build_can_be_tried_again() {
        let super::HttpError(status, message) = tripletrail::Error::IndexBuilding.into();
        assert_eq!(status, 503);
        assert!(message.contains("still being built"), "{message}");
    }

    /// Only the requests that take a dataset's writer lock go to the write threads (#1036).
    #[test]
    fn only_writes_go_to_the_write_threads() {
        use tiny_http::{Header, Method, TestRequest};
        let request = |method: Method, path: &str, kind: Option<&str>| {
            let mut r = TestRequest::new().with_method(method).with_path(path);
            if let Some(kind) = kind {
                r = r.with_header(Header::from_bytes("Content-Type", kind).unwrap());
            }
            super::takes_writer_lock(&r.into())
        };
        let update = Some("application/sparql-update");
        let form = Some("application/x-www-form-urlencoded");
        for (method, path, kind) in [
            (Method::Post, "/ds/update", form),
            (Method::Post, "/ds", update),
            (Method::Post, "/ds/patch", Some("application/rdf-patch")),
            (Method::Put, "/ds/data?default", Some("text/turtle")),
            (Method::Delete, "/ds/data?graph=urn:g", None),
            (Method::Patch, "/ds/api/Track/t1", Some("application/json")),
            (Method::Post, "/update", update),
        ] {
            assert!(request(method, path, kind), "{path}");
        }
        for (method, path, kind) in [
            (Method::Get, "/ds/data?default", None),
            (Method::Post, "/ds/query", form),
            (Method::Post, "/ds/sparql", form),
            (Method::Post, "/ds/sparql", update),
            (Method::Post, "/ds/graphql", Some("application/json")),
            (Method::Post, "/ds/shacl", Some("text/turtle")),
            (Method::Post, "/ds/search/similar", form),
            (Method::Post, "/ds/search/results", form),
            (Method::Post, "/ds/mcp", Some("application/json")),
            (Method::Post, "/$/datasets", form),
            (Method::Options, "/ds/update", None),
        ] {
            assert!(!request(method, path, kind), "{path}");
        }
    }

    /// The N-Quads text of all `.rete` parts of an upload shares one limit (#505).
    #[test]
    fn rete_parts_share_one_text_limit() {
        let rete = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/rete-fixtures/dataset.rete"),
        )
        .unwrap();
        let one = crate::rete::nquads_of(&rete, usize::MAX).unwrap().len();
        let parts = || vec![(None, rete.as_slice()), (None, rete.as_slice())];
        assert_eq!(
            super::read_parts(vec![(None, rete.as_slice())], one)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(super::read_parts(parts(), 2 * one).unwrap().len(), 2);
        let Err(e) = super::read_parts(parts(), 2 * one - 1) else {
            panic!("two parts went past the limit");
        };
        assert_eq!(e.0, 413);
    }

    use super::*;

    /// Only requests to a dataset wait for its compaction's cutover (#760).
    #[test]
    fn only_dataset_requests_hold_a_read() {
        for url in [
            "/",
            "/$/ping",
            "/$/ready",
            "/$/metrics",
            "/$/ui/app.js",
            "/$/compact/kg",
        ] {
            assert_eq!(request_dataset(url), None, "{url}");
        }
        assert_eq!(request_dataset("/kg/sparql?query=x"), Some(("kg", false)));
        assert_eq!(request_dataset("/kg"), Some(("kg", false)));
        assert_eq!(request_dataset("/kg/tiles/0/0/0"), Some(("kg", false)));
        assert_eq!(request_dataset("/sparql?query=x"), Some(("sparql", true)));
        assert_eq!(
            request_dataset("/favicon.ico"),
            Some(("favicon.ico", false))
        );
    }

    /// Open for changes unless every caller is identified or both tokens are set (#401).
    #[test]
    fn a_server_is_open_for_what_no_token_guards() {
        assert_eq!(OpenFor::of(false, false, false), Some(OpenFor::Both));
        assert_eq!(OpenFor::of(false, true, false), Some(OpenFor::Admin));
        assert_eq!(OpenFor::of(false, false, true), Some(OpenFor::Writes));
        assert_eq!(OpenFor::of(false, true, true), None);
        for update in [false, true] {
            for admin in [false, true] {
                assert_eq!(OpenFor::of(true, update, admin), None);
            }
        }
    }

    /// A header tiny_http refuses is left out instead of panicking the worker (#400).
    #[test]
    fn a_header_value_outside_ascii_is_left_out() {
        assert!(header("Location", "/ds/describe?iri=http://example.org/a").is_some());
        assert!(header("Location", "http://example.org/Liège").is_none());
    }

    #[test]
    fn json_strings_are_quoted_and_escaped() {
        assert_eq!(json_string("a \"b\"\n"), r#""a \"b\"\n""#);
    }
}
