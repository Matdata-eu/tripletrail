// Types of the TripleTrail JavaScript client (#223).

/** An IRI or a blank node of a SPARQL JSON result. */
export interface ResourceTerm {
  type: "uri" | "bnode";
  value: string;
}

/** A literal of a SPARQL JSON result: its text, with its datatype or its language. */
export interface ResultLiteral {
  type: "literal";
  value: string;
  datatype?: string;
  "xml:lang"?: string;
  /** The base direction of text in a language (`"…"@ar--rtl`). */
  "its:dir"?: "ltr" | "rtl";
}

/** A triple term (RDF 1.2) of a SPARQL JSON result. */
export interface TripleTerm {
  type: "triple";
  value: { subject: Term; predicate: Term; object: Term };
}

/** A term of a SPARQL JSON result; `type` tells which. */
export type Term = ResourceTerm | ResultLiteral | TripleTerm;

export type Row = Record<string, Term>;

export interface SelectResult {
  variables: string[];
  rows: Row[];
  /** The server cut the answer at its row budget (`partial: true`). */
  incomplete: boolean;
}

export type Value = string | number | bigint | boolean;

/**
 * A number, `bigint` or boolean for a literal of such a datatype, else the text of the term: for
 * a triple term its N-Triples form, `<<( <urn:s> <urn:p> "o" )>>`.
 */
export function toValue(term: Term | undefined): Value | undefined;
export function toValues(result: SelectResult): Record<string, Value | undefined>[];

/** An IRI as a value for `bindings`; an RDF/JS named node fits too. */
export interface IriTerm {
  termType: "NamedNode";
  value: string;
}

/** A literal as a value for `bindings`; an RDF/JS literal fits too. */
export interface LiteralTerm {
  termType: "Literal";
  value: string;
  language: string;
  datatype: IriTerm;
}

/** The full IRI, without angle brackets. */
export function iri(value: string): IriTerm;
/**
 * Text as it is, or a number or boolean with its datatype; `languageOrDatatype` is a language
 * tag (`"fr"`) or a datatype (`iri("http://www.w3.org/2001/XMLSchema#date")`).
 */
export function literal(
  value: string | number | bigint | boolean,
  languageOrDatatype?: string | IriTerm,
): LiteralTerm;

/**
 * Values for the variables of a query or an update, by name without `?`: made with `iri` and
 * `literal`, RDF/JS terms, or terms of a `select` row.
 */
export type Bindings = Record<string, IriTerm | LiteralTerm | Term>;

export class TripleTrailError extends Error {
  status: number;
  body: string;
  /** True when the query's timeout passed, before the answer began or during it. */
  timedOut: boolean;
}

export interface ClientOptions {
  /** The dataset of queries, updates and graphs (`ds`). */
  dataset?: string;
  /** Sent as `Authorization: Bearer`. */
  token?: string;
  /** Sent as `X-API-Key`. */
  apiKey?: string;
  headers?: Record<string, string>;
  fetch?: typeof fetch;
}

export interface QueryOptions {
  /** Values for the query's variables, never written into its text. */
  bindings?: Bindings;
  /** `default-graph-uri`: the default graph of the query. */
  defaultGraphs?: string[];
  /** `named-graph-uri`: its named graphs. */
  namedGraphs?: string[];
  /** Seconds; the server takes it if it is below its own timeout. */
  timeout?: number;
  /** A row budget below the server's. */
  maxRows?: number;
  /** Answer the first rows of a larger result instead of refusing it (413). */
  partial?: boolean;
  /**
   * The `version` of a write: a replica answers once it holds that write, or refuses with a 503
   * when it doesn't in time.
   */
  minVersion?: string;
  /** The format of the answer, for `query` and `construct`. */
  accept?: string;
  signal?: AbortSignal;
}

/** Where a write stands, as far as the server tells. */
export interface WriteResult {
  /** For the `minVersion` of a read from a replica; for a dataset on disk. */
  version?: string;
  /** How many replicas hold the write already, on a server with `--sync-replicas`. */
  replicas?: number;
}

/** The quads an update added and removed, net, over the whole request. */
export interface UpdateCounts extends WriteResult {
  added: number;
  removed: number;
}

export interface UpdateOptions {
  /** Values for the update's variables, never written into its text. */
  bindings?: Bindings;
  /** `using-graph-uri`. */
  usingGraphs?: string[];
  /** `using-named-graph-uri`. */
  usingNamedGraphs?: string[];
  timeout?: number;
  signal?: AbortSignal;
}

/**
 * What a request may send: what `fetch` takes, and in Node a stream (a `Readable`, or
 * `Readable.toWeb(…)`), which is sent as it is read.
 */
export type Body = NonNullable<RequestInit["body"]> | AsyncIterable<Uint8Array>;

export interface RequestOptions {
  params?: Record<string, string | number | string[] | undefined | null>;
  headers?: Record<string, string>;
  body?: Body;
  signal?: AbortSignal;
}

/** A graph IRI, or `null` (or `"default"`) for the default graph. */
export type GraphName = string | null;

export class TripleTrail {
  constructor(url: string, options?: ClientOptions);
  readonly url: string;
  readonly datasetName: string;
  readonly graphs: GraphStore;
  readonly admin: Admin;
  /** The version of the newest write made with this object, once the server gave one. */
  readonly lastVersion: string | undefined;
  dataset(name: string): TripleTrail;
  request(method: string, path: string, options?: RequestOptions): Promise<Response>;
  query(query: string, options?: QueryOptions): Promise<Response>;
  select(query: string, options?: QueryOptions): Promise<SelectResult>;
  ask(query: string, options?: QueryOptions): Promise<boolean>;
  construct(query: string, options?: QueryOptions): Promise<string>;
  /** What the update changed, net; `null` when the server does not say. */
  update(update: string, options?: UpdateOptions): Promise<UpdateCounts | null>;
}

export class GraphStore {
  get(
    graph: GraphName,
    options?: { accept?: string; minVersion?: string; signal?: AbortSignal },
  ): Promise<string>;
  put(graph: GraphName, data: Body, options?: { contentType?: string; signal?: AbortSignal }): Promise<WriteResult>;
  post(graph: GraphName, data: Body, options?: { contentType?: string; signal?: AbortSignal }): Promise<WriteResult>;
  delete(graph: GraphName, options?: { signal?: AbortSignal }): Promise<WriteResult>;
}

export interface CreateDatasetOptions {
  type?: "mem" | "disk";
  location?: string;
  mode?: string;
  aliasOf?: string;
  [parameter: string]: string | undefined;
}

export class Admin {
  ping(): Promise<boolean>;
  ready(): Promise<{ ready: boolean; [key: string]: unknown }>;
  server(): Promise<Record<string, unknown>>;
  datasets(): Promise<Record<string, unknown>[]>;
  dataset(name: string): Promise<Record<string, unknown>>;
  createDataset(name: string, options?: CreateDatasetOptions): Promise<void>;
  deleteDataset(name: string, options?: { deleteFiles?: boolean; force?: boolean }): Promise<void>;
  stats(name?: string): Promise<Record<string, unknown>>;
}
