package hopdb

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"sync"
	"testing"
)

func server(t *testing.T, env ...string) (*DB, func()) {
	t.Helper()
	bin := os.Getenv("HOPDB_BIN")
	if bin == "" {
		bin = "../../target/release/hopdb"
	}
	c := exec.Command(bin, "serve", "--db", filepath.Join(t.TempDir(), "t.hop"), "--listen", "127.0.0.1:0")
	c.Env, c.Stderr = append(os.Environ(), env...), os.Stderr
	out, err := c.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := c.Start(); err != nil {
		t.Fatal(err)
	}
	stop := sync.OnceFunc(func() { c.Process.Kill(); c.Wait() })
	t.Cleanup(stop)
	line, err := bufio.NewReader(out).ReadString('\n')
	if err != nil {
		t.Fatal("the server did not start: ", err)
	}
	return Connect("http" + strings.Fields(strings.SplitN(line, "http", 2)[1])[0]), stop
}

type fixture struct {
	Name, Query string
	Params      json.RawMessage
	Transaction []struct {
		Query  string
		Params json.RawMessage
	}
	Columns     []string
	Rows        [][]any
	Results     [][][]any
	Counts      *Counts
	Error       string
	Truncated   bool
	MaxRows     int   `json:"max_rows"`
	EdgesWalked int64 `json:"edges_walked"`
}

func read(t *testing.T, b []byte, into any) {
	t.Helper()
	d := json.NewDecoder(bytes.NewReader(b))
	d.UseNumber()
	if err := d.Decode(into); err != nil {
		t.Fatal(err)
	}
}
func params(t *testing.T, b json.RawMessage) Params {
	if b == nil {
		return nil
	}
	var p map[string]any
	read(t, b, &p)
	return numbers(p).(map[string]any)
}
func same(t *testing.T, name string, want, got [][]any) {
	t.Helper()
	if len(want) == 0 && len(got) == 0 {
		return
	}
	for _, r := range want {
		numbers(r)
	}
	if !reflect.DeepEqual(want, got) {
		t.Errorf("%s: want %v, got %v", name, want, got)
	}
}

func TestConformance(t *testing.T) {
	db, _ := server(t)
	ctx := context.Background()
	b, err := os.ReadFile("../conformance.json")
	if err != nil {
		t.Fatal(err)
	}
	var all []fixture
	read(t, b, &all)
	for _, c := range all {
		d := *db
		if c.MaxRows > 0 {
			d.MaxRows = c.MaxRows
		}
		if c.Transaction != nil {
			var s []Statement
			for _, x := range c.Transaction {
				s = append(s, Statement{x.Query, params(t, x.Params)})
			}
			r, err := d.Transaction(ctx, s...)
			if Code(err) != c.Error {
				t.Fatalf("%s: %v", c.Name, err)
			}
			for i, x := range c.Results {
				same(t, c.Name, x, r[i].Rows)
			}
			continue
		}
		r, err := d.Query(ctx, c.Query, params(t, c.Params))
		if Code(err) != c.Error {
			t.Fatalf("%s: %v", c.Name, err)
		}
		if err != nil {
			continue
		}
		same(t, c.Name, c.Rows, r.Rows)
		if len(c.Columns) > 0 && !reflect.DeepEqual(c.Columns, r.Columns) {
			t.Errorf("%s: columns %v", c.Name, r.Columns)
		}
		if r.Truncated != c.Truncated {
			t.Errorf("%s: truncated is %v", c.Name, r.Truncated)
		}
		if c.Counts != nil && (c.Counts.NodesCreated != r.Counts.NodesCreated || c.Counts.EdgesCreated != r.Counts.EdgesCreated) {
			t.Errorf("%s: counts %+v", c.Name, r.Counts)
		}
		if c.EdgesWalked > 0 && (r.Trace.EdgesWalked != c.EdgesWalked || !strings.Contains(r.Trace.String(), "Expand")) {
			t.Errorf("%s: trace %v", c.Name, r.Trace)
		}
	}
}

func TestTokensScanAndFailures(t *testing.T) {
	db, stop := server(t, "HOPDB_TOKEN=w", "HOPDB_READ_TOKEN=r")
	ctx := context.Background()
	want := func(code string, err error) {
		t.Helper()
		if Code(err) != code {
			t.Fatalf("want %s, got %v", code, err)
		}
	}
	_, err := db.Query(ctx, "RETURN 1", nil)
	want("unauthorized", err)
	r := *db
	r.Token = "r"
	_, err = r.Query(ctx, "CREATE (:X)", nil)
	want("read_only", err)
	db.Token = "w"
	a, err := db.Query(ctx, "UNWIND [1, 9007199254740993] AS n RETURN n AS id, 'x' AS name", nil)
	if err != nil {
		t.Fatal(err)
	}
	var got []struct {
		ID   int64
		Name string
	}
	if err := a.Scan(&got); err != nil || len(got) != 2 || got[1].ID != 9007199254740993 || got[0].Name != "x" {
		t.Fatal(got, err)
	}
	if _, err = db.Query(ctx, "RETURN $x", Params{"x": math.NaN()}); err == nil {
		t.Fatal("NaN was sent")
	}
	if s, err := db.Schema(ctx); err != nil || s["nodes"] != 0.0 {
		t.Fatal(s, err)
	}
	gone, cancel := context.WithCancel(ctx)
	cancel()
	if _, err = db.Query(gone, "RETURN 1", nil); Code(err) != "connection" {
		t.Fatal(err)
	}
	stop()
	_, err = db.Query(ctx, "RETURN 1", nil)
	want("connection", err)
}

func TestManyGoroutines(t *testing.T) {
	db, _ := server(t)
	ctx := context.Background()
	if _, err := db.Query(ctx, "CREATE (:Counter {n: 0})", nil); err != nil {
		t.Fatal(err)
	}
	var wg sync.WaitGroup
	for range 300 {
		wg.Go(func() {
			if _, err := db.Query(ctx, "MATCH (c:Counter) SET c.n = c.n + 1", nil); err != nil {
				t.Error(err)
			}
		})
	}
	wg.Wait()
	r, err := db.Query(ctx, "MATCH (c:Counter) RETURN c.n", nil)
	if err != nil || r.Rows[0][0] != int64(300) {
		t.Fatal(r, err)
	}
}
