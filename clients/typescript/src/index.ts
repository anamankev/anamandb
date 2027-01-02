/** Whole numbers too big for `number` arrive as `bigint`, and `bigint` can be sent. */
export type Value = null | boolean | number | bigint | string | Value[] | { [key: string]: Value };
export type Params = Record<string, unknown>;

export interface Node<P = Record<string, Value>> { _node: number; labels: string[]; props: P }
export interface Edge<P = Record<string, Value>> { _edge: number; src: number; dst: number; type: string; props: P }

/** One step of the plan. Times are in microseconds. */
export interface Step {
  op: string; detail: string; depth: number; estimated_rows: number; rows_in: number; rows_out: number; us: number;
  reads: { gets: number; seeks: number; rows: number }; note?: string;
}
export interface Trace {
  id: number; query: string; total_us: number; plan_us: number; plan_cached: boolean; exec_us: number; commit_us: number;
  ops: Step[]; edges_walked: number;
  /** [step, from, edge, to, type], in the order they were walked. Long walks are cut; `edges_walked` is not. */
  walk: [number, number, number, number, string][];
  advice: { kind: string; why: string; fix: string | null; wasted_reads: number }[];
}
export interface Counts { nodes_created: number; nodes_deleted: number; edges_created: number; edges_deleted: number; props_set: number }

/**
 * `query`, `conflict`, `timeout`, `too_large`, `read_only`, `storage`, `unauthorized` or `connection`.
 * After `connection` a write may or may not have happened.
 */
export class HopdbError extends Error {
  readonly code: string;
  constructor(code: string, message: string, cause?: unknown) {
    super(message, { cause });
    this.name = "HopdbError";
    this.code = code;
  }
}

export class Result<Row = Record<string, Value>> implements Iterable<Row> {
  readonly columns: string[];
  /** Rows as lists, in column order. */
  readonly values: Value[][];
  readonly truncated: boolean;
  readonly counts: Counts;
  readonly trace: Trace | undefined;
  constructor(body: { columns: string[]; rows: Value[][]; truncated: boolean; counts: Counts; trace?: Trace }) {
    this.columns = body.columns;
    this.values = body.rows;
    this.truncated = body.truncated;
    this.counts = body.counts;
    this.trace = body.trace;
  }
  /** Rows as objects keyed by column. */
  get rows(): Row[] {
    return this.values.map(v => Object.fromEntries(this.columns.map((c, i) => [c, v[i]])) as Row);
  }
  [Symbol.iterator](): Iterator<Row> {
    return this.rows[Symbol.iterator]();
  }
}

export interface Options {
  token?: string;
  /** The server stops a query after this many milliseconds. Default 30,000. */
  timeout?: number;
  /** Default 10,000. */
  maxRows?: number;
  /** Set to false for smaller answers without traces. */
  trace?: boolean;
}
export interface Statement { query: string; params?: Params }

// The third argument of a reviver and JSON.rawJSON are newer than TypeScript's own types.
const raw = (JSON as unknown as { rawJSON(s: string): unknown }).rawJSON;
const parse = JSON.parse as (s: string, f: (k: string, v: unknown, c: { source?: string }) => unknown) => unknown;
const encode = (v: unknown) => JSON.stringify(v, (k, x: unknown) => {
  if (typeof x === "bigint") return raw(x.toString());
  if (typeof x === "number" && !Number.isFinite(x)) throw new TypeError(`numbers must be finite: ${k}`);
  return ArrayBuffer.isView(x) && !(x instanceof DataView) ? Array.from(x as Float32Array) : x;
});
const decode = (s: string) => parse(s, (_, v, c) => typeof v === "number" && !Number.isSafeInteger(v) && /^-?\d+$/.test(c.source ?? "") ? BigInt(c.source!) : v);

/** A hopdb database over HTTP. Share one instance. */
export class Hopdb {
  readonly #url: string;
  readonly #options: Options;
  constructor(url = "http://127.0.0.1:7979", options: Options = {}) {
    this.#url = url.replace(/\/+$/, "");
    this.#options = options;
  }
  /** A copy with some options changed. */
  with(options: Options): Hopdb {
    return new Hopdb(this.#url, { ...this.#options, ...options });
  }
  /** Runs one statement. `Row` types the rows; it isn't checked at run time. */
  async query<Row = Record<string, Value>>(query: string, params: Params = {}): Promise<Result<Row>> {
    return new Result<Row>(await this.#send("/v1/query", { ...this.#body(), query, params }));
  }
  /** Runs all statements or none of them. Later statements see what earlier ones wrote. */
  async transaction(statements: Statement[]): Promise<Result[]> {
    const r = await this.#send<{ results: ConstructorParameters<typeof Result>[0][] }>("/v1/transaction", { ...this.#body(), statements });
    return r.results.map(x => new Result(x));
  }
  /** Counts, labels, relationship types and indexes. */
  schema(): Promise<{ nodes: number; edges: number; labels: Record<string, number>; types: Record<string, number>; indexes: { kind: string; label: string; property: string }[] }> {
    return this.#send("/v1/schema");
  }
  /** Builds indexes for slow queries seen so far, keeping those that help. */
  async tune(): Promise<{ query: string; change: string; before_us: number; after_us: number; kept: boolean }[]> {
    return (await this.#send<{ changes: [] }>("/v1/tune", this.#body())).changes;
  }
  #body() {
    return { timeout_ms: this.#options.timeout ?? 30_000, max_rows: this.#options.maxRows ?? 10_000, trace: this.#options.trace ?? true };
  }
  async #send<T>(path: string, body?: object): Promise<T> {
    const headers: Record<string, string> = {};
    if (this.#options.token) headers["authorization"] = `Bearer ${this.#options.token}`;
    if (body) headers["content-type"] = "application/json";
    const send = body && encode(body);
    let status: number, text: string;
    try {
      // The server enforces the timeout; this one is for a server that stopped answering.
      const r = await fetch(this.#url + path, { headers, ...(send && { method: "POST", body: send }), signal: AbortSignal.timeout((this.#options.timeout ?? 30_000) + 10_000) });
      [status, text] = [r.status, await r.text()];
    } catch (e) {
      throw new HopdbError("connection", `no answer from ${this.#url}`, e);
    }
    let j: { error?: { code: string; message: string } };
    try {
      j = decode(text) as typeof j;
    } catch (e) {
      throw new HopdbError("connection", `${this.#url} answered ${status} without JSON: is this a hopdb server?`, e);
    }
    if (status !== 200) throw new HopdbError(j?.error?.code ?? "connection", j?.error?.message ?? `${this.#url} answered ${status}`);
    return j as T;
  }
}
