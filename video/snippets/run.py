"""Runs the four snippets shown in the film against a sample graph and writes what they printed to output.json."""
import json, os, pathlib, subprocess, tempfile, time
here = pathlib.Path(__file__).parent; root = here.parent.parent; c = root / "clients"
Q = "MATCH (a:Person {id: $id})-[:FOLLOWS]->(b)-[:FOLLOWS]->(c) WHERE NOT (a)-[:FOLLOWS]->(c) AND c <> a RETURN c.name AS name, count(b) AS shared ORDER BY shared DESC, name LIMIT 3"
code = {l: (here / f"{l}.txt").read_text() for l in ["Java", "TypeScript", "Python", "Go"]}
with tempfile.TemporaryDirectory() as d:
    d = pathlib.Path(d); bin = root / "target/release/hopdb"
    subprocess.run([bin, "demo", "--db", d / "t.hop"], check=True, stdout=subprocess.DEVNULL)
    p = subprocess.Popen([bin, "serve", "--db", d / "t.hop", "--listen", "127.0.0.1:0"], stdout=subprocess.PIPE, text=True)
    url = p.stdout.readline().split("API on ")[1].split()[0]
    try:
        (d / "S.java").write_text('import hopdb.client.*; import java.util.*;\npublic class S { record Suggestion(String name, int shared) {}\npublic static void main(String[] a) { String url = "%s", question = "%s";\n%s db.close(); } }' % (url, Q, code["Java"]))
        (d / "node_modules").mkdir(); (d / "node_modules/hopdb").symlink_to(c / "typescript")
        (d / "s.mts").write_text(f'import {{ Hopdb }} from "hopdb"; const url = "{url}", question = "{Q}";\n' + code["TypeScript"])
        (d / "s.py").write_text(f'import hopdb\nurl, question = "{url}", "{Q}"\n' + code["Python"] + "db.close()\n")
        (d / "go").mkdir(); (d / "go/go.mod").write_text(f"module s\ngo 1.25\nrequire hopdb v0.0.0\nreplace hopdb => {c / 'go'}\n")
        (d / "go/main.go").write_text('package main\nimport ("context"; "fmt"; "hopdb")\nfunc main() { ctx, url, question := context.Background(), "%s", "%s"\nvar people []struct { Name string; Shared int }\n%s if err != nil { panic(err) } }' % (url, Q, code["Go"].replace("}\nfor", "}\nfor").rstrip() + "\n"))
        run = lambda *a, **k: subprocess.run(a, check=True, capture_output=True, text=True, **k).stdout
        out = {"Java": run("java", "-cp", c / "java/target/classes", d / "S.java"), "TypeScript": run("node", d / "s.mts", cwd=d),
               "Python": run("python3", d / "s.py", env={**os.environ, "PYTHONPATH": str(c / "python")}), "Go": run("go", "run", ".", cwd=d / "go")}
    finally:
        p.kill(); p.wait()
assert len(set(out.values())) == 1, out
(here / "output.json").write_text(json.dumps({l: {"src": code[l].rstrip(), "out": out[l].rstrip()} for l in code}, indent=1))
print(out["Java"])
