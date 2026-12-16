package app.freefall;

import android.accessibilityservice.AccessibilityService;
import android.accessibilityservice.GestureDescription;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.graphics.Path;
import android.graphics.Point;
import android.net.Uri;
import android.os.Bundle;
import android.view.Display;
import android.view.WindowManager;
import android.view.accessibility.AccessibilityNodeInfo;
import app.freefall.Screen.Refused;
import java.text.Normalizer;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;
import org.json.JSONObject;

/** Does what one `act` message says. */
final class Hands {
    private final FreefallService service;
    private final Screen screen;

    Hands(FreefallService service, Screen screen) {
        this.service = service;
        this.screen = screen;
    }

    void act(JSONObject m) throws Exception {
        String what = m.getString("do");
        // Freefall never presses its own buttons: its settings and its questions are the user's.
        AccessibilityNodeInfo front = screen.front();
        if (front != null && screen.isOwn(front) && !what.equals("open")) {
            throw new Refused("Freefall itself is in front");
        }
        switch (what) {
            case "tap" -> tap(m, m.optInt("times", 1));
            case "long_press" -> gesture(stroke(m, "x", "y", "x", "y", 0, 700));
            case "swipe" -> gesture(stroke(m, "x", "y", "x2", "y2", 0, m.optInt("ms", 300)));
            case "type" -> insert(service.findFocus(AccessibilityNodeInfo.FOCUS_INPUT), m.getString("text"));
            case "key" -> key(m.getString("key"));
            case "open" -> open(m.getString("text"));
            case "press" -> check(control(m).performAction(AccessibilityNodeInfo.ACTION_CLICK));
            case "focus" -> focus(control(m));
            case "set_text" -> {
                AccessibilityNodeInfo field = control(m);
                focus(field);
                insert(field, m.getString("text"));
            }
            default -> throw new Refused("bad_command: " + what);
        }
    }

    private AccessibilityNodeInfo control(JSONObject m) throws Refused {
        return screen.control(m.optString("table"), m.optInt("n"));
    }

    private static void check(boolean done) throws Refused {
        if (!done) {
            throw new Refused("the app refused the action");
        }
    }

    private void tap(JSONObject m, int times) throws Exception {
        GestureDescription.StrokeDescription[] taps = new GestureDescription.StrokeDescription[times];
        for (int i = 0; i < times; i++) {
            taps[i] = stroke(m, "x", "y", "x", "y", i * 150L, 50);
        }
        gesture(taps);
    }

    private GestureDescription.StrokeDescription stroke(
            JSONObject m, String x, String y, String x2, String y2, long start, long ms) throws Exception {
        Point size = new Point();
        Display display = service.getSystemService(WindowManager.class).getDefaultDisplay();
        display.getRealSize(size); // the whole screen, as in the screenshot
        Path path = new Path();
        path.moveTo((float) (m.getDouble(x) * size.x), (float) (m.getDouble(y) * size.y));
        path.lineTo((float) (m.getDouble(x2) * size.x), (float) (m.getDouble(y2) * size.y));
        return new GestureDescription.StrokeDescription(path, start, ms);
    }

    private void gesture(GestureDescription.StrokeDescription... strokes) throws Exception {
        GestureDescription.Builder g = new GestureDescription.Builder();
        for (GestureDescription.StrokeDescription s : strokes) {
            g.addStroke(s);
        }
        CompletableFuture<Boolean> done = new CompletableFuture<>();
        boolean sent = service.dispatchGesture(g.build(), new AccessibilityService.GestureResultCallback() {
            @Override
            public void onCompleted(GestureDescription g) {
                done.complete(true);
            }

            @Override
            public void onCancelled(GestureDescription g) {
                done.complete(false); // the user touched the screen
            }
        }, null);
        check(sent && done.get(5, TimeUnit.SECONDS));
    }

    private static void focus(AccessibilityNodeInfo node) throws Refused {
        check(node.isFocused()
                || node.performAction(AccessibilityNodeInfo.ACTION_FOCUS)
                || node.performAction(AccessibilityNodeInfo.ACTION_CLICK));
    }

    /** Types at the cursor (or over the selection). */
    private static void insert(AccessibilityNodeInfo field, String text) throws Refused {
        edit(field, text, false);
    }

    private static void edit(AccessibilityNodeInfo field, String text, boolean backspace) throws Refused {
        if (field == null || !field.refresh() || !field.isEditable()) {
            throw new Refused("no text field has the focus");
        }
        if (Screen.isSecret(field)) {
            throw new Refused("secure_field: the user types passwords");
        }
        CharSequence now = field.isShowingHintText() || field.getText() == null ? "" : field.getText();
        int a = field.getTextSelectionStart();
        int b = field.getTextSelectionEnd();
        if (a < 0 || b < 0 || Math.max(a, b) > now.length()) {
            a = b = now.length();
        }
        int from = Math.min(a, b);
        int to = Math.max(a, b);
        if (backspace && from == to && from > 0) {
            from = Character.offsetByCodePoints(now, from, -1);
        }
        Bundle all = new Bundle();
        String next = now.subSequence(0, from) + text + now.subSequence(to, now.length());
        all.putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, next);
        check(field.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, all));
        Bundle cursor = new Bundle();
        cursor.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, from + text.length());
        cursor.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, from + text.length());
        field.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, cursor);
    }

    private void key(String key) throws Refused {
        AccessibilityNodeInfo field = service.findFocus(AccessibilityNodeInfo.FOCUS_INPUT);
        switch (key) {
            case "back" -> check(service.performGlobalAction(AccessibilityService.GLOBAL_ACTION_BACK));
            case "delete" -> edit(field, "", true);
            case "enter" -> {
                if (field == null) {
                    throw new Refused("no text field has the focus");
                }
                check(field.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER.getId()));
            }
            default -> throw new Refused("bad_command: " + key);
        }
    }

    private void open(String what) throws Refused {
        Intent intent;
        if (what.startsWith("https://") || what.startsWith("http://")) {
            intent = new Intent(Intent.ACTION_VIEW, Uri.parse(what)).addCategory(Intent.CATEGORY_BROWSABLE);
        } else {
            intent = app(what);
        }
        if (intent == null) {
            throw new Refused("no app is called that");
        }
        try {
            service.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        } catch (android.content.ActivityNotFoundException e) {
            throw new Refused("nothing here opens that");
        }
    }

    /** The app with that name; else the only one whose name starts with or holds it. */
    private Intent app(String name) {
        PackageManager packages = service.getPackageManager();
        Intent launcher = new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER);
        List<ResolveInfo> all = packages.queryIntentActivities(launcher, 0);
        String wanted = plain(name);
        for (int how = 0; how < 3; how++) {
            ResolveInfo found = null;
            int count = 0;
            for (ResolveInfo r : all) {
                String label = plain(r.loadLabel(packages).toString());
                if (how == 0 ? label.equals(wanted) : how == 1 ? label.startsWith(wanted) : label.contains(wanted)) {
                    found = r;
                    count++;
                }
            }
            if (count == 1 || (how == 0 && count > 0)) {
                return new Intent(launcher).setClassName(found.activityInfo.packageName, found.activityInfo.name);
            }
        }
        return null;
    }

    private static String plain(String s) {
        return Normalizer.normalize(s, Normalizer.Form.NFKD).replaceAll("\\p{M}", "").toLowerCase(Locale.ROOT).trim();
    }
}
