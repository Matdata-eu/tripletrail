// Types of the TripleTrail JavaScript client (#223).

/** A term of a SPARQL JSON result. */
export interface Term {
  type: "uri" | "literal" | "bnode" | "triple";
  value: string;
  datatype?: string;
  "xml:lang"?: string;
}

export type Row = Record<string, Term>;

export interface SelectResult {
  variables: string[];
  rows: Row[];
  /** The server cut the answer at its row budget (`partial: true`). */
  incomplete: boolean;
}

export type Value = string | number | bigint | boolean;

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
  /** The format of the answer, for `query` and `construct`. */
  accept?: string;
  signal?: AbortSignal;
}

/** The quads an update added and removed, net, over the whole request. */
export interface UpdateCounts {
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

export interface RequestOptions {
  params?: Record<string, string | number | string[] | undefined | null>;
  headers?: Record<string, string>;
  body?: BodyInit;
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
  get(graph: GraphName, options?: { accept?: string; signal?: AbortSignal }): Promise<string>;
  put(graph: GraphName, data: BodyInit, options?: { contentType?: string; signal?: AbortSignal }): Promise<void>;
  post(graph: GraphName, data: BodyInit, options?: { contentType?: string; signal?: AbortSignal }): Promise<void>;
  delete(graph: GraphName, options?: { signal?: AbortSignal }): Promise<void>;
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
