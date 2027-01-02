package hopdb.client;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.Executors;
import java.util.concurrent.ThreadLocalRandom;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Many clients move money between accounts while the server is killed with kill -9 over and over.
 * Every read must see one moment in time: the total never changes, no account goes negative, and each
 * balance equals what its transfers say. After every crash, each confirmed transfer must exist exactly once.
 *
 * Run: java -cp target/classes:target/test-classes hopdb.client.Torture ROUNDS CLIENTS MILLISECONDS
 */
public final class Torture {
    static final int ACCOUNTS = 40, START = 100;
    final Set<String> confirmed = ConcurrentHashMap.newKeySet(), unsure = ConcurrentHashMap.newKeySet();
    final AtomicLong reads = new AtomicLong(), refused = new AtomicLong();
    final List<String> problems = java.util.Collections.synchronizedList(new ArrayList<>());

    void check(Hopdb db) {
        // One statement, so one snapshot.
        var rows = db.query("""
            MATCH (a:Account)
            OPTIONAL MATCH (a)-[o:SENT]->()
            WITH a, sum(o.amount) AS sent
            OPTIONAL MATCH (a)<-[i:SENT]-()
            RETURN a.id AS id, a.balance AS balance, sent, sum(i.amount) AS got""").rows();
        long total = 0;
        for (var r : rows) {
            long b = r.getLong("balance"), want = START - r.getLong("sent") + r.getLong("got");
            total += b;
            if (b < 0 || b != want) problems.add("account " + r.get("id") + " has " + b + ", its transfers say " + want);
        }
        if (rows.size() != ACCOUNTS || total != (long) ACCOUNTS * START) problems.add("a read saw " + rows.size() + " accounts holding " + total);
        reads.incrementAndGet();
    }

    void client(Hopdb db, AtomicBoolean stop, String name) {
        var r = ThreadLocalRandom.current();
        for (int n = 0; !stop.get(); n++) {
            String id = name + "-" + n;
            try {
                if (r.nextInt(12) == 0) {
                    check(db);
                    continue;
                }
                int a = r.nextInt(ACCOUNTS), b = (a + 1 + r.nextInt(ACCOUNTS - 1)) % ACCOUNTS, amount = 1 + r.nextInt(60);
                var p = Map.of("a", a, "b", b, "amount", amount, "id", id);
                Result done;
                if (r.nextBoolean()) {
                    done = db.query("MATCH (a:Account {id: $a}), (b:Account {id: $b}) WHERE a.balance >= $amount "
                        + "SET a.balance = a.balance - $amount, b.balance = b.balance + $amount CREATE (a)-[t:SENT {id: $id, amount: $amount}]->(b)", p);
                } else {
                    // the same in several statements: later ones only act if the first did
                    done = db.transaction(
                        new Statement("MATCH (a:Account {id: $a}), (b:Account {id: $b}) WHERE a.balance >= $amount CREATE (a)-[:SENT {id: $id, amount: $amount}]->(b)", p),
                        new Statement("MATCH (a:Account {id: $a})-[t:SENT]->(b) WHERE t.id = $id SET a.balance = a.balance - t.amount", p),
                        new Statement("MATCH (a:Account {id: $a})-[t:SENT]->(b) WHERE t.id = $id SET b.balance = b.balance + t.amount", p)).getFirst();
                }
                if (done.count("edges_created") == 1) confirmed.add(id); else refused.incrementAndGet();
            } catch (HopdbException e) {
                if (!e.code().equals("connection")) problems.add(id + ": " + e.code() + " " + e.getMessage());
                unsure.add(id);
                return;
            }
        }
    }

    void afterCrash(Hopdb db) {
        check(db);
        var seen = new HashSet<String>();
        for (var r : db.withMaxRows(1_000_000).withoutTrace().query("MATCH (:Account)-[t:SENT]->() RETURN t.id AS id")) {
            if (!seen.add(r.getString("id"))) problems.add(r.get("id") + " happened twice");
        }
        for (String id : confirmed) if (!seen.contains(id)) problems.add(id + " was confirmed and is gone");
        for (String id : seen) if (!confirmed.contains(id) && !unsure.contains(id)) problems.add(id + " exists but was never confirmed");
        confirmed.addAll(seen); // from here on, whatever survived must stay
        unsure.clear();
    }

    static Torture run(int rounds, int clients, int millis) throws Exception {
        var t = new Torture();
        try (var s = new ServerForTests(Map.of())) {
            try (var db = Hopdb.connect(s.url)) {
                db.query("CREATE UNIQUE INDEX FOR (a:Account) ON (a.id)");
                db.query("UNWIND range(0, $n) AS i CREATE (:Account {id: i, balance: $start})", Map.of("n", ACCOUNTS - 1, "start", START));
            }
            for (int round = 0; round < rounds; round++) {
                var stop = new AtomicBoolean();
                try (var db = Hopdb.connect(s.url)) {
                    if (round > 0) t.afterCrash(db);
                    try (var pool = Executors.newVirtualThreadPerTaskExecutor()) {
                        for (int c = 0; c < clients; c++) {
                            String name = round + "-" + c;
                            pool.submit(() -> t.client(db, stop, name));
                        }
                        Thread.sleep(millis / 2 + ThreadLocalRandom.current().nextInt(millis));
                        s.kill();
                        stop.set(true);
                    }
                }
                s.start(Map.of(), "127.0.0.1:0");
            }
            try (var db = Hopdb.connect(s.url)) {
                t.afterCrash(db);
            }
            s.kill();
            int ok = new ProcessBuilder(ServerForTests.BIN, "check", "--db", s.file.toString()).inheritIO().start().waitFor();
            if (ok != 0) t.problems.add("hopdb check found damage");
        }
        return t;
    }

    public static void main(String[] a) throws Exception {
        int rounds = a.length > 0 ? Integer.parseInt(a[0]) : 10, clients = a.length > 1 ? Integer.parseInt(a[1]) : 64, millis = a.length > 2 ? Integer.parseInt(a[2]) : 2000;
        var t = run(rounds, clients, millis);
        System.out.printf("%d kills with %d clients: %,d transfers confirmed, %,d refused for lack of money, %,d consistent reads, %d problems%n", rounds, clients, t.confirmed.size(), t.refused.get(), t.reads.get(), t.problems.size());
        t.problems.stream().limit(20).forEach(System.out::println);
        System.exit(t.problems.isEmpty() ? 0 : 1);
    }
}
