package app.freefall;

import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.io.Reader;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.Iterator;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import org.json.JSONObject;

/** Sends the brain's requests with the phone's own HTTPS and certificates. */
final class Net {
    private final Map<Long, HttpURLConnection> open = new ConcurrentHashMap<>();
    private final ExecutorService threads = Executors.newCachedThreadPool();

    void start(Brain brain, JSONObject request) {
        threads.execute(() -> run(brain, request));
    }

    void cancel(long id) {
        HttpURLConnection c = open.remove(id);
        if (c != null) {
            threads.execute(c::disconnect);
        }
    }

    void close() {
        for (Long id : open.keySet()) {
            cancel(id);
        }
        threads.shutdown();
    }

    private void run(Brain brain, JSONObject request) {
        long id = request.optLong("id");
        HttpURLConnection c = null;
        try {
            c = (HttpURLConnection) new URL(request.getString("url")).openConnection();
            open.put(id, c);
            c.setInstanceFollowRedirects(false); // a redirect could carry the key to another host
            c.setConnectTimeout(10_000);
            c.setReadTimeout(request.optInt("timeout_ms", 120_000));
            c.setRequestMethod("POST");
            c.setDoOutput(true);
            c.setRequestProperty("Content-Type", "application/json");
            c.setRequestProperty("User-Agent", "freefall");
            JSONObject headers = request.getJSONObject("headers");
            for (Iterator<String> i = headers.keys(); i.hasNext(); ) {
                String name = i.next();
                c.setRequestProperty(name, headers.getString(name));
            }
            byte[] body = request.getString("body").getBytes(StandardCharsets.UTF_8);
            c.setFixedLengthStreamingMode(body.length);
            try (OutputStream out = c.getOutputStream()) {
                out.write(body);
            }
            int status = c.getResponseCode();
            String type = c.getContentType();
            brain.send("op", "http", "id", id, "status", status, "type", type == null ? "" : type);
            InputStream in = status < 400 ? c.getInputStream() : c.getErrorStream();
            if (in != null) {
                // A reader, so a character is never cut between two chunks.
                try (Reader reader = new InputStreamReader(in, StandardCharsets.UTF_8)) {
                    char[] chunk = new char[8192];
                    for (int n; (n = reader.read(chunk)) >= 0; ) {
                        brain.send("op", "http", "id", id, "data", new String(chunk, 0, n));
                    }
                }
            }
            brain.send("op", "http", "id", id, "end", true);
        } catch (Exception e) {
            // The kind of failure only: a message may hold the address.
            String why = e instanceof IOException ? "network: " : "request: ";
            brain.send("op", "http", "id", id, "end", true, "error", why + e.getClass().getSimpleName());
        } finally {
            open.remove(id);
            if (c != null) {
                c.disconnect();
            }
        }
    }
}
