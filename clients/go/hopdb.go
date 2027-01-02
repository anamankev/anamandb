// Package hopdb talks to a hopdb server over HTTP. It needs only the standard library.
//
//	db := hopdb.Connect("http://127.0.0.1:7979")
//	r, err := db.Query(ctx, `MATCH (a:Person {id: $id})-[:FOLLOWS]->(b) RETURN b.name AS name`, hopdb.Params{"id": 7})
//	var friends []struct{ Name string }
//	err = r.Scan(&friends)
package hopdb

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"strings"
	"time"
)

// Params are the values of a query's $parameters.
type Params map[string]any

// Statement is one query of a transaction.
type Statement struct {
	Query  string `json:"query"`
	Params Params `json:"params,omitempty"`
}

// Error is a refusal by the database, or a failure to reach it.
type Error struct {
	// Code is query, conflict, timeout, too_large, read_only, storage, unauthorized or connection.
	// After connection a write may or may not have happened.
	Code    string `json:"code"`
	Message string `json:"message"`
	cause   error
}

func (e *Error) Error() string { return e.Code + ": " + e.Message }
func (e *Error) Unwrap() error { return e.cause }

// Code returns the hopdb code inside err, or "".
func Code(err error) string {
	if e := (*Error)(nil); errors.As(err, &e) {
		return e.Code
	}
	return ""
}

// Step is one step of a plan.
type Step struct {
	Op      string  `json:"op"`
	Detail  string  `json:"detail"`
	Depth   int     `json:"depth"`
	RowsIn  int64   `json:"rows_in"`
	RowsOut int64   `json:"rows_out"`
	Micros  float64 `json:"us"`
	Reads   struct{ Gets, Seeks, Rows int64 }
	Note    string `json:"note"`
}

// Trace is what the database did to answer a query.
type Trace struct {
	ID          int64   `json:"id"`
	TotalMicros float64 `json:"total_us"`
	PlanMicros  float64 `json:"plan_us"`
	RunMicros   float64 `json:"exec_us"`
	Commit      float64 `json:"commit_us"`
	EdgesWalked int64   `json:"edges_walked"`
	Steps       []Step  `json:"ops"`
}

func (t *Trace) String() string {
	var b strings.Builder
	fmt.Fprintf(&b, "%.1f us, %d links walked\n", t.TotalMicros, t.EdgesWalked)
	for _, s := range t.Steps {
		fmt.Fprintf(&b, "%10.1f us %8d rows %8d reads  %s%s %s\n", s.Micros, s.RowsOut, s.Reads.Gets+s.Reads.Seeks+s.Reads.Rows, strings.Repeat("  ", s.Depth), s.Op, s.Detail)
	}
	return b.String()
}

// Counts is what a statement changed.
type Counts struct {
	NodesCreated int64 `json:"nodes_created"`
	NodesDeleted int64 `json:"nodes_deleted"`
	EdgesCreated int64 `json:"edges_created"`
	EdgesDeleted int64 `json:"edges_deleted"`
	PropsSet     int64 `json:"props_set"`
}

// Result holds the rows of a statement.
type Result struct {
	Columns []string
	// Rows hold nil, bool, int64, float64, string, []any and map[string]any.
	Rows      [][]any
	Truncated bool
	Counts    Counts
	// Trace is nil if tracing was turned off.
	Trace *Trace
}

// UnmarshalJSON keeps whole numbers exact.
func (r *Result) UnmarshalJSON(b []byte) error {
	type plain Result
	d := json.NewDecoder(bytes.NewReader(b))
	d.UseNumber()
	if err := d.Decode((*plain)(r)); err != nil {
		return err
	}
	for _, row := range r.Rows {
		for i := range row {
			row[i] = numbers(row[i])
		}
	}
	return nil
}

func numbers(v any) any {
	switch v := v.(type) {
	case json.Number:
		if n, err := v.Int64(); err == nil {
			return n
		}
		f, _ := v.Float64()
		return f
	case []any:
		for i := range v {
			v[i] = numbers(v[i])
		}
	case map[string]any:
		for k := range v {
			v[k] = numbers(v[k])
		}
	}
	return v
}

// Scan fills a pointer to a slice of structs, matching columns to fields the way encoding/json does.
func (r *Result) Scan(slice any) error {
	rows := make([]map[string]any, len(r.Rows))
	for i, row := range r.Rows {
		rows[i] = make(map[string]any, len(row))
		for j, v := range row {
			rows[i][r.Columns[j]] = v
		}
	}
	b, err := json.Marshal(rows)
	if err != nil {
		return err
	}
	return json.Unmarshal(b, slice)
}

// DB is a database. It is safe for use by many goroutines. The options may be changed before first use, or on a copy.
type DB struct {
	url   string
	Token string
	// Timeout is when the server stops a query. A context can end the wait sooner.
	Timeout time.Duration
	MaxRows int
	NoTrace bool
	HTTP    *http.Client
}

// Connect opens no connection yet: the first query does.
func Connect(url string) *DB {
	t := http.DefaultTransport.(*http.Transport).Clone()
	t.MaxIdleConnsPerHost = 64
	return &DB{url: strings.TrimRight(url, "/"), Timeout: 30 * time.Second, MaxRows: 10_000, HTTP: &http.Client{Transport: t}}
}

type request struct {
	Query      string      `json:"query,omitempty"`
	Params     Params      `json:"params,omitempty"`
	Statements []Statement `json:"statements,omitzero"`
	TimeoutMS  int64       `json:"timeout_ms"`
	MaxRows    int         `json:"max_rows"`
	Trace      bool        `json:"trace"`
}

func (db *DB) request() *request {
	return &request{TimeoutMS: db.Timeout.Milliseconds(), MaxRows: db.MaxRows, Trace: !db.NoTrace}
}

// Query runs one statement.
func (db *DB) Query(ctx context.Context, query string, params Params) (*Result, error) {
	q := db.request()
	q.Query, q.Params = query, params
	r := new(Result)
	if err := db.send(ctx, "/v1/query", q, r); err != nil {
		return nil, err
	}
	return r, nil
}

// Transaction runs all statements or none of them. Later statements see what earlier ones wrote.
func (db *DB) Transaction(ctx context.Context, statements ...Statement) ([]*Result, error) {
	q := db.request()
	q.Statements = append([]Statement{}, statements...)
	var r struct{ Results []*Result }
	err := db.send(ctx, "/v1/transaction", q, &r)
	return r.Results, err
}

// Schema returns counts, labels, relationship types and indexes.
func (db *DB) Schema(ctx context.Context) (map[string]any, error) {
	var m map[string]any
	err := db.send(ctx, "/v1/schema", nil, &m)
	return m, err
}

// Change is an index the tuner tried.
type Change struct {
	Query, Change string
	Before        float64 `json:"before_us"`
	After         float64 `json:"after_us"`
	Kept          bool
}

// Tune builds indexes for slow queries seen so far, keeping those that help.
func (db *DB) Tune(ctx context.Context) ([]Change, error) {
	var r struct{ Changes []Change }
	err := db.send(ctx, "/v1/tune", db.request(), &r)
	return r.Changes, err
}

func (db *DB) send(ctx context.Context, path string, body *request, into any) error {
	lost := func(err error, f string, a ...any) error {
		return &Error{Code: "connection", Message: fmt.Sprintf(f, a...), cause: err}
	}
	ctx, cancel := context.WithTimeout(ctx, db.Timeout+10*time.Second)
	defer cancel()
	method, data := http.MethodGet, io.Reader(nil)
	if body != nil {
		b, err := json.Marshal(body)
		if err != nil {
			return err
		}
		method, data = http.MethodPost, bytes.NewReader(b)
	}
	q, err := http.NewRequestWithContext(ctx, method, db.url+path, data)
	if err != nil {
		return err
	}
	if body != nil {
		q.Header.Set("Content-Type", "application/json")
	}
	if db.Token != "" {
		q.Header.Set("Authorization", "Bearer "+db.Token)
	}
	a, err := db.HTTP.Do(q)
	if err != nil {
		return lost(err, "no answer from %s: %v", db.url, err)
	}
	defer a.Body.Close()
	text, err := io.ReadAll(a.Body)
	if err != nil {
		return lost(err, "the answer from %s was cut off: %v", db.url, err)
	}
	if a.StatusCode != http.StatusOK {
		var e struct{ Error *Error }
		if json.Unmarshal(text, &e) == nil && e.Error != nil {
			return e.Error
		}
		return lost(nil, "%s answered %s: is this a hopdb server?", db.url, a.Status)
	}
	if err := json.Unmarshal(text, into); err != nil {
		return lost(err, "%s sent an answer that can't be read: %v", db.url, err)
	}
	return nil
}
