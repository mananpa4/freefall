package app.freefall;

import android.accessibilityservice.AccessibilityService;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.KeyEvent;
import android.view.accessibility.AccessibilityEvent;
import java.util.function.Consumer;
import org.json.JSONObject;

/**
 * Sees the screen, acts and shows the pill with Stop. It works only between a
 * request of the user and the end of that task: no screenshot outside it.
 */
public final class FreefallService extends AccessibilityService {
    private static FreefallService instance;
    /** The last lines said, for the activity. Main thread only. */
    static Consumer<String> listener = line -> {};

    private final Handler main = new Handler(Looper.getMainLooper());
    private final Screen screen = new Screen(this);
    private final Hands hands = new Hands(this, screen);
    private Overlay overlay;
    private Session session;
    private long volumeDown;

    /** Main thread. Null until the user turns the service on. */
    static FreefallService get() {
        return instance;
    }

    @Override
    protected void onServiceConnected() {
        instance = this;
        overlay = new Overlay(this);
    }

    @Override
    public void onAccessibilityEvent(AccessibilityEvent event) {}

    @Override
    public void onInterrupt() {
        stop();
    }

    @Override
    public boolean onUnbind(Intent intent) {
        instance = null;
        end();
        return false;
    }

    /** Volume down twice stops, like Esc twice on a computer. */
    @Override
    protected boolean onKeyEvent(KeyEvent e) {
        if (e.getKeyCode() == KeyEvent.KEYCODE_VOLUME_DOWN && e.getAction() == KeyEvent.ACTION_DOWN
                && e.getRepeatCount() == 0) {
            if (e.getEventTime() - volumeDown < 600) {
                stop();
            }
            volumeDown = e.getEventTime();
        }
        return false;
    }

    /** Start a task, or correct the running one. Main thread. */
    void ask(String text) {
        try {
            if (session == null) {
                session = new Session(new Brain(new Settings(this).forBrain()));
            }
        } catch (Exception e) {
            say(String.valueOf(e.getMessage()));
            return;
        }
        session.ask(text);
    }

    void stop() {
        if (session != null) {
            session.stop();
        }
    }

    /** End the session: the next request starts one with the settings of then. */
    void end() {
        if (session != null) {
            session.close();
            session = null;
        }
        if (overlay != null) {
            overlay.hide();
        }
    }

    String labelOf(String name) {
        PackageManager p = getPackageManager();
        try {
            return p.getApplicationInfo(name, 0).loadLabel(p).toString();
        } catch (PackageManager.NameNotFoundException e) {
            return ""; // not a launcher app
        }
    }

    private void say(String text) {
        listener.accept(text);
    }

    private final class Session {
        private final Brain brain;
        private final Net net = new Net();
        private volatile boolean closed;
        private volatile boolean working;
        /** A question is on the screen: nothing acts until the user answers. */
        private volatile String question;

        Session(Brain brain) {
            this.brain = brain;
            new Thread(this::listen, "freefall-brain").start();
            new Thread(this::watch, "freefall-screen").start();
        }

        void ask(String text) {
            overlay.show(getString(R.string.working), FreefallService.this::stop);
            new Thread(() -> {
                try {
                    Thread.sleep(400); // Freefall's own window goes away first
                    screen.send(brain);
                } catch (InterruptedException e) {
                    return;
                }
                brain.send("op", "say", "text", text);
            }, "freefall-ask").start();
        }

        void stop() {
            brain.send("op", "stop");
            answer(false);
        }

        void close() {
            closed = true;
            stop();
            net.close();
            new Thread(brain::close).start();
        }

        private void answer(boolean yes) {
            String id = question;
            if (id != null) {
                question = null;
                brain.send("op", "answer", "id", id, "approved", yes);
            }
            overlay.closeQuestion();
        }

        /** Screenshots, only while a task runs. Android allows about one a second. */
        private void watch() {
            try {
                while (!closed) {
                    long start = SystemClock.uptimeMillis();
                    if (working) {
                        screen.send(brain);
                    }
                    long took = SystemClock.uptimeMillis() - start;
                    Thread.sleep(working ? Math.max(50, 1050 - took) : 100);
                }
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        }

        private void listen() {
            while (!closed) {
                try {
                    JSONObject m = brain.next();
                    if (m != null) {
                        handle(m);
                    }
                } catch (Exception e) {
                    main.post(() -> say(e.getClass().getSimpleName()));
                }
            }
        }

        private void handle(JSONObject m) {
            switch (m.optString("op")) {
                case "act" -> {
                    String error = act(m);
                    brain.send("op", "done", "id", m.optLong("id"), "ok", error.isEmpty(), "error", error);
                }
                case "http" -> net.start(brain, m);
                case "http_cancel" -> net.cancel(m.optLong("id"));
                case "confirm" -> {
                    question = m.optString("id");
                    main.post(() -> overlay.ask(m.optString("summary"), this::answer));
                }
                case "label" -> {
                    if (!m.optString("label").equals("Waiting for you")) {
                        question = null; // answered, timed out or stopped
                        main.post(overlay::closeQuestion);
                    }
                }
                case "working" -> {
                    boolean was = working;
                    working = m.optBoolean("on");
                    if (was && !working) {
                        main.post(overlay::finish);
                    }
                }
                case "say" -> show(m.optString("text"));
                case "error" -> show(m.optString("message"));
                case "draw" -> main.post(() -> overlay.draw(m));
                default -> {}
            }
        }

        private void show(String text) {
            main.post(() -> {
                overlay.say(text);
                say(text);
            });
        }

        private String act(JSONObject m) {
            if (question != null || closed) {
                return "a question is open";
            }
            try {
                hands.act(m);
                return "";
            } catch (Exception e) {
                return e.getMessage() == null ? e.getClass().getSimpleName() : e.getMessage();
            }
        }
    }
}
