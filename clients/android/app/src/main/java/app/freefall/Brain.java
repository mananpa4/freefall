package app.freefall;

import java.util.concurrent.locks.ReadWriteLock;
import java.util.concurrent.locks.ReentrantReadWriteLock;
import org.json.JSONException;
import org.json.JSONObject;

/** The Rust brain (clients/mobile); its messages are listed in src/lib.rs there. */
final class Brain {
    static {
        System.loadLibrary("freefall_mobile");
    }

    /** Calls share it; closing waits for them, so none uses a freed session. */
    private final ReadWriteLock lock = new ReentrantReadWriteLock();
    private long handle;

    /** Throws RuntimeException with the reason when the settings are wrong. */
    Brain(JSONObject settings) {
        handle = create(settings.toString());
    }

    boolean send(Object... pairs) {
        JSONObject message = json(pairs);
        lock.readLock().lock();
        try {
            return handle != 0 && send(handle, message.toString());
        } finally {
            lock.readLock().unlock();
        }
    }

    boolean frame(byte[] jpeg, JSONObject about) {
        lock.readLock().lock();
        try {
            return handle != 0 && frame(handle, jpeg, about.toString());
        } finally {
            lock.readLock().unlock();
        }
    }

    /** The next message, or null after a short wait. */
    JSONObject next() throws JSONException {
        lock.readLock().lock();
        try {
            String text = handle == 0 ? null : next(handle, 200);
            return text == null ? null : new JSONObject(text);
        } finally {
            lock.readLock().unlock();
        }
    }

    void close() {
        lock.writeLock().lock();
        try {
            long h = handle;
            handle = 0;
            free(h);
        } finally {
            lock.writeLock().unlock();
        }
    }

    static JSONObject json(Object... pairs) {
        JSONObject o = new JSONObject();
        try {
            for (int i = 0; i < pairs.length; i += 2) {
                o.put((String) pairs[i], pairs[i + 1]);
            }
        } catch (JSONException e) {
            throw new IllegalArgumentException(e);
        }
        return o;
    }

    private static native long create(String settings);

    private static native boolean send(long handle, String message);

    private static native boolean frame(long handle, byte[] jpeg, String about);

    private static native String next(long handle, int timeoutMs);

    private static native void free(long handle);
}
