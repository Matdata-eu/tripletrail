// What a TypeScript user of the client writes: `npm test` here compiles it with and without the
// DOM library. Nothing runs.

import { createReadStream } from "node:fs";
import { Readable } from "node:stream";
import { TripleTrail, iri, literal, toValue, toValues } from "../src/index.js";
import type { Term, Value } from "../src/index.js";

const client = new TripleTrail("http://localhost:7878", { dataset: "app", fetch });

export async function terms(): Promise<Term | undefined> {
  const result = await client.select("SELECT ?t { BIND(TRIPLE(<urn:a>, <urn:b>, 1) AS ?t) }", {
    bindings: { a: iri("urn:a"), b: literal(1) },
  });
  const t: Term = result.rows[0].t;
  const value: Value | undefined = toValues(result)[0].t;
  if (t.type === "triple") {
    // @ts-expect-error: the value of a triple term is not text
    t.value.trim();
    return t.value.subject;
  }
  if (t.type === "literal") {
    const direction: "ltr" | "rtl" | undefined = t["its:dir"];
    console.log(t.value.trim(), t.datatype, t["xml:lang"], direction, value);
  } else {
    // @ts-expect-error: an IRI has no datatype
    console.log(t.datatype);
  }
  // A term of a row is a value for the next query.
  await client.ask("ASK { ?s ?p ?t }", { bindings: { t } });
  console.log(toValue(t));
  return undefined;
}

export async function ownWrite(replica: TripleTrail): Promise<boolean> {
  const changed = await client.update("INSERT DATA { <urn:a> <urn:b> 1 }");
  const { version, replicas } = await client.graphs.post(null, "<urn:a> <urn:b> 2 .");
  const held: number = replicas ?? 0;
  const newest: string | undefined = changed?.version ?? version ?? client.lastVersion;
  await replica.graphs.get(null, { minVersion: newest });
  return held > 0 || replica.ask("ASK { <urn:a> <urn:b> 1 }", { minVersion: newest });
}

export async function bodies(signal: AbortSignal): Promise<Response> {
  await client.graphs.put("urn:g", "<urn:a> <urn:b> 1 .", { signal });
  await client.graphs.put("urn:g", new TextEncoder().encode("<urn:a> <urn:b> 1 ."));
  await client.graphs.put("urn:g", createReadStream("app.ttl"));
  await client.graphs.post("urn:g", Readable.toWeb(createReadStream("app.ttl")));
  // @ts-expect-error: a number is not a body
  await client.graphs.put("urn:g", 1);
  return client.request("POST", "app/query", { body: new URLSearchParams({ query: "ASK {}" }) });
}
