// enterprise#120: a read-only policy the builder writes loads in the sparql-guard proxy
// unchanged. Each read-only rule of sparql-guard's examples (policy-examples.json) is built
// with `turtle()`, put in a policy, and given to the proxy's command line, as
// tripletrail-enterprise's bench/access-cost runs it (`serve --config`); the test passes when
// the proxy loads it and answers /healthz. It needs the proxy, so it is skipped unless
// SPARQL_GUARD_CLI names its dist/cli.js (the npm package @matdata/sparql-guard, 1.0.0 as the
// bench pins it):
//
//   SPARQL_GUARD_CLI=…/node_modules/@matdata/sparql-guard/dist/cli.js \
//     node --test crates/tripletrail-server/ui/test/proxy-load.test.js
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const net = require("node:net");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");
const rows = require("../admin/row-rules.js");
const templates = require("./policy-templates.json");
const kinds = (p) => rows.valueKind(templates.properties.find((x) => x.path === p[p.length - 1]));
// The examples, and the rules that the page's templates make (enterprise#329).
const examples = [...require("./policy-examples.json").examples, ...templates.cases.map((c, i) => ({
  name: `template-${i + 1}-${c.template}`, id: templates.shape, kind: c.kind, form: rows.fromTemplate(c.template, c.given) })),
// A copy of a dataset's shape with the note of its source, as the server writes it (enterprise#330).
{ name: "copy", id: "urn:test:copy", kind: "visibleIf", copy: `@prefix sh: <http://www.w3.org/ns/shacl#> .
<urn:test:copy> a sh:NodeShape ; <http://www.w3.org/ns/prov#wasDerivedFrom> <http://example.org/Known> ;
  sh:targetClass <http://example.org/Section> ; sh:property [ sh:path <http://example.org/line> ; sh:in ( "25" "36" ) ] .` }];
const NATIVE = require("../native-terms.json").terms;

const cli = process.env.SPARQL_GUARD_CLI;
const SG = "https://matdata.eu/ns/sparql-guard#";

const freePort = () => new Promise((resolve, reject) => {
  const s = net.createServer().listen(0, "127.0.0.1", () => {
    const { port } = s.address();
    s.close(() => resolve(port));
  }).on("error", reject);
});

/** A policy file with one read-only policy whose rule uses the builder's shape. */
function policyFile(example) {
  const shape = example.copy || rows.turtle({ ...example.form, kind: example.kind, id: example.id }, kinds);
  assert.strictEqual(rows.nativeRule(example.kind, NATIVE), undefined, example.name);
  return `${shape}
@prefix sg: <${SG}> .
<urn:test:policy:${example.name}> a sg:Policy ; sg:agent sg:Anyone ; sg:readAllGraphs true ;
  sg:${example.kind} <${example.id}> .
`;
}

for (const example of examples.filter((e) => e.kind !== "editableIf")) {
  test(`sparql-guard loads the builder's ${example.name} unchanged`, { skip: !cli && "SPARQL_GUARD_CLI is not set" }, async (t) => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "tt-proxy-load-"));
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    const port = await freePort();
    const policies = path.join(dir, "policies.ttl");
    fs.writeFileSync(policies, policyFile(example));
    const config = path.join(dir, "config.json");
    fs.writeFileSync(config, JSON.stringify({ upstream: "http://127.0.0.1:9/sparql", port, path: "/sparql",
      policies: [policies], auth: { anonymous: true }, watchPolicies: false }));
    const proxy = spawn(process.execPath, [cli, "serve", "--config", config], { stdio: ["ignore", "pipe", "pipe"] });
    let log = "";
    proxy.stdout.on("data", (c) => { log += c; });
    proxy.stderr.on("data", (c) => { log += c; });
    t.after(() => proxy.kill());
    let exited = null;
    proxy.on("exit", (code) => { exited = code; });
    for (let i = 0; i < 120; i++) {
      assert.strictEqual(exited, null, `sparql-guard stopped (${exited}):\n${log}`);
      const r = await fetch(`http://127.0.0.1:${port}/healthz`).catch(() => null);
      if (r && r.ok) return;
      await new Promise((r) => setTimeout(r, 250));
    }
    assert.fail(`sparql-guard did not answer in 30 s:\n${log}`);
  });
}
