package app.freefall;

import android.accessibilityservice.AccessibilityService;
import android.graphics.Bitmap;
import android.graphics.Rect;
import android.hardware.HardwareBuffer;
import android.os.SystemClock;
import android.text.InputType;
import android.view.Display;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityWindowInfo;
import java.io.ByteArrayOutputStream;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;
import org.json.JSONArray;
import org.json.JSONObject;

/** What is on the screen: a small JPEG and the controls of the app in front. */
final class Screen {
    private static final int LONG_SIDE = 1280;
    private static final int MAX_CONTROLS = 120;
    private static final int MAX_NODES = 3000;

    /** A control as the brain saw it. */
    private record Control(AccessibilityNodeInfo node, String name) {}

    private final FreefallService service;
    private List<Control> controls = new ArrayList<>();
    private String table = "";
    private long tables;

    Screen(FreefallService service) {
        this.service = service;
    }

    /** Takes a screenshot and gives it to the brain. False when there is none (a protected screen). */
    boolean send(Brain brain) throws InterruptedException {
        CountDownLatch taken = new CountDownLatch(1);
        AtomicReference<Bitmap> result = new AtomicReference<>();
        long at = SystemClock.uptimeMillis();
        service.takeScreenshot(Display.DEFAULT_DISPLAY, Runnable::run, new AccessibilityService.TakeScreenshotCallback() {
            @Override
            public void onSuccess(AccessibilityService.ScreenshotResult shot) {
                try (HardwareBuffer buffer = shot.getHardwareBuffer()) {
                    Bitmap hardware = Bitmap.wrapHardwareBuffer(buffer, shot.getColorSpace());
                    if (hardware != null) {
                        result.set(hardware.copy(Bitmap.Config.ARGB_8888, false));
                        hardware.recycle();
                    }
                }
                taken.countDown();
            }

            @Override
            public void onFailure(int error) {
                taken.countDown();
            }
        });
        if (!taken.await(3, TimeUnit.SECONDS) || result.get() == null) {
            return false;
        }
        Bitmap full = result.get();
        double scale = Math.min(1.0, LONG_SIDE / (double) Math.max(full.getWidth(), full.getHeight()));
        int w = (int) Math.round(full.getWidth() * scale);
        int h = (int) Math.round(full.getHeight() * scale);
        Bitmap small = Bitmap.createScaledBitmap(full, w, h, true);
        ByteArrayOutputStream jpeg = new ByteArrayOutputStream();
        small.compress(Bitmap.CompressFormat.JPEG, 75, jpeg);
        small.recycle();
        full.recycle();

        AccessibilityNodeInfo root = front();
        JSONArray rows = new JSONArray();
        String app = root == null ? "" : service.labelOf(String.valueOf(root.getPackageName()));
        synchronized (this) {
            controls = new ArrayList<>();
            table = "t" + (++tables);
            if (root != null && !isOwn(root)) {
                walk(root, scale, w, h, rows, new int[] {0});
            }
            return brain.frame(jpeg.toByteArray(), Brain.json(
                    "app", app, "age_ms", SystemClock.uptimeMillis() - at, "table", table, "elements", rows));
        }
    }

    /** The app window in front, never Freefall's own overlay. */
    AccessibilityNodeInfo front() {
        for (AccessibilityWindowInfo w : service.getWindows()) { // front to back
            if (w.getType() != AccessibilityWindowInfo.TYPE_ACCESSIBILITY_OVERLAY
                    && w.getType() != AccessibilityWindowInfo.TYPE_INPUT_METHOD
                    && w.isActive()) {
                return w.getRoot();
            }
        }
        for (AccessibilityWindowInfo w : service.getWindows()) {
            if (w.getType() == AccessibilityWindowInfo.TYPE_APPLICATION) {
                return w.getRoot();
            }
        }
        return null;
    }

    boolean isOwn(AccessibilityNodeInfo node) {
        return service.getPackageName().contentEquals(String.valueOf(node.getPackageName()));
    }

    private void walk(AccessibilityNodeInfo node, double scale, int w, int h, JSONArray rows, int[] seen) {
        if (++seen[0] > MAX_NODES || controls.size() >= MAX_CONTROLS || !node.isVisibleToUser() || node.isPassword()) {
            return;
        }
        if (node.isClickable() || node.isEditable()) {
            Rect r = new Rect();
            node.getBoundsInScreen(r);
            int x = (int) Math.max(0, r.left * scale);
            int y = (int) Math.max(0, r.top * scale);
            int right = (int) Math.min(w, r.right * scale);
            int bottom = (int) Math.min(h, r.bottom * scale);
            String name = name(node);
            if (right > x && bottom > y && !(name.isEmpty() && !node.isEditable())) {
                controls.add(new Control(node, name));
                JSONObject row = Brain.json(
                        "n", controls.size(), "role", role(node), "title", name, "enabled", node.isEnabled(),
                        "x", x, "y", y, "w", right - x, "h", bottom - y);
                rows.put(row);
            }
        }
        for (int i = 0; i < node.getChildCount(); i++) {
            AccessibilityNodeInfo child = node.getChild(i);
            if (child != null) {
                walk(child, scale, w, h, rows, seen);
            }
        }
    }

    private static String role(AccessibilityNodeInfo node) {
        String c = String.valueOf(node.getClassName());
        if (node.isEditable()) {
            return "field";
        }
        if (node.isCheckable()) {
            return c.contains("Radio") ? "radio" : "checkbox";
        }
        return c.contains("Tab") ? "tab" : c.contains("Image") && !c.contains("Button") ? "image" : "button";
    }

    /** A field's label, never what is typed in it; for the rest, the text on it. */
    private static String name(AccessibilityNodeInfo node) {
        StringBuilder out = new StringBuilder();
        if (node.isEditable()) {
            add(out, node.getContentDescription());
            add(out, node.getHintText());
        } else {
            gather(node, out, 0);
        }
        String text = out.toString();
        return text.substring(0, text.offsetByCodePoints(0, Math.min(80, text.codePointCount(0, text.length()))));
    }

    private static void gather(AccessibilityNodeInfo node, StringBuilder out, int depth) {
        if (node.isPassword() || node.isEditable() || out.length() > 80 || depth > 6) {
            return;
        }
        CharSequence about = node.getContentDescription();
        add(out, about != null && about.length() > 0 ? about : node.getText());
        for (int i = 0; i < node.getChildCount(); i++) {
            AccessibilityNodeInfo child = node.getChild(i);
            if (child != null && !child.isClickable()) {
                gather(child, out, depth + 1);
            }
        }
    }

    private static void add(StringBuilder out, CharSequence text) {
        if (text != null && text.length() > 0) {
            out.append(out.length() > 0 ? " " : "").append(text.toString().replaceAll("\\s+", " ").trim());
        }
    }

    /** The control the brain named, only while it still is that control. */
    synchronized AccessibilityNodeInfo control(String wanted, int n) throws Refused {
        if (!table.equals(wanted) || n < 1 || n > controls.size()) {
            throw new Refused("stale_target");
        }
        Control c = controls.get(n - 1);
        if (!c.node().refresh() || !c.node().isVisibleToUser() || !name(c.node()).equals(c.name())) {
            throw new Refused("stale_target");
        }
        return c.node();
    }

    static boolean isSecret(AccessibilityNodeInfo node) {
        int type = node.getInputType();
        int variation = type & (InputType.TYPE_MASK_CLASS | InputType.TYPE_MASK_VARIATION);
        return node.isPassword()
                || variation == (InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD)
                || variation == (InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_VARIATION_PASSWORD);
    }

    /** An action that was not done; the message goes to the brain. */
    static final class Refused extends Exception {
        Refused(String why) {
            super(why);
        }
    }
}
