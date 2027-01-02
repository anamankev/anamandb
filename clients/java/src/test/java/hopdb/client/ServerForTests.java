package hopdb.client;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Map;

/** The real server on a throwaway file. Set HOPDB_BIN to use another build. */
final class ServerForTests implements AutoCloseable {
    static final String BIN = System.getenv().getOrDefault("HOPDB_BIN", "../../target/release/hopdb");
    final Path file;
    Process process;
    String url;

    ServerForTests(Map<String, String> env) throws IOException {
        file = Files.createTempDirectory("hopdb").resolve("test.hop");
        start(env, "127.0.0.1:0");
    }

    void start(Map<String, String> env, String listen) throws IOException {
        var b = new ProcessBuilder(BIN, "serve", "--db", file.toString(), "--listen", listen).redirectError(ProcessBuilder.Redirect.INHERIT);
        b.environment().putAll(env);
        process = b.start();
        String line = new BufferedReader(new InputStreamReader(process.getInputStream())).readLine();
        if (line == null) throw new IOException("the server did not start");
        url = line.replaceAll(".*(http://\\S+).*", "$1");
    }

    /** kill -9 */
    void kill() throws InterruptedException {
        process.destroyForcibly().waitFor();
    }

    @Override
    public void close() throws Exception {
        kill();
        Files.deleteIfExists(file);
        Files.delete(file.getParent());
    }
}
