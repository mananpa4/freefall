package app.freefall;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.PixelFormat;
import android.graphics.drawable.GradientDrawable;
import android.os.Handler;
import android.os.Looper;
import android.view.Gravity;
import android.view.View;
import android.view.WindowManager;
import android.view.WindowManager.LayoutParams;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;
import java.util.ArrayList;
import java.util.List;
import java.util.function.Consumer;
import org.json.JSONObject;

/** The pill with Stop, the question before a risky step, and Guide's marks. Main thread only. */
final class Overlay {
    private static final int SHOWN_AFTER_MS = 8000;

    private final Context context;
    private final WindowManager windows;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable hide = this::hide;
    private LinearLayout pill;
    private TextView line;
    private Button stop;
    private LinearLayout question;
    private Marks marks;

    Overlay(Context context) {
        this.context = context;
        windows = context.getSystemService(WindowManager.class);
    }

    void show(String text, Runnable onStop) {
        hide();
        pill = box(LinearLayout.HORIZONTAL);
        line = text(text);
        line.setMaxLines(4);
        pill.addView(line, new LinearLayout.LayoutParams(0, LayoutParams.WRAP_CONTENT, 1));
        stop = button(R.string.stop, v -> onStop.run());
        pill.addView(stop);
        windows.addView(pill, params(Gravity.TOP));
    }

    void say(String text) {
        if (line != null) {
            line.setText(text);
            line.announceForAccessibility(text);
        }
    }

    /** The task is over: the last line stays a moment. */
    void finish() {
        closeQuestion();
        if (stop != null) {
            stop.setVisibility(View.GONE);
        }
        main.removeCallbacks(hide);
        main.postDelayed(hide, SHOWN_AFTER_MS);
    }

    void hide() {
        main.removeCallbacks(hide);
        closeQuestion();
        remove(pill);
        remove(marks);
        pill = null;
        line = null;
        stop = null;
        marks = null;
    }

    void ask(String summary, Consumer<Boolean> answer) {
        closeQuestion();
        question = box(LinearLayout.VERTICAL);
        question.addView(text(context.getString(R.string.ask)));
        question.addView(text(summary));
        LinearLayout buttons = new LinearLayout(context);
        buttons.setGravity(Gravity.END);
        buttons.addView(button(R.string.no, v -> answer.accept(false)));
        Button yes = button(R.string.yes, v -> answer.accept(true));
        yes.setFilterTouchesWhenObscured(true); // nothing may cover what the user agrees to
        buttons.addView(yes);
        question.addView(buttons);
        windows.addView(question, params(Gravity.BOTTOM));
    }

    void closeQuestion() {
        remove(question);
        question = null;
    }

    void draw(JSONObject mark) {
        if (marks == null) {
            marks = new Marks(context);
            LayoutParams p = params(Gravity.TOP);
            p.width = LayoutParams.MATCH_PARENT;
            p.height = LayoutParams.MATCH_PARENT;
            p.flags |= LayoutParams.FLAG_NOT_TOUCHABLE | LayoutParams.FLAG_LAYOUT_NO_LIMITS;
            p.setFitInsetsTypes(0);
            p.layoutInDisplayCutoutMode = LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
            p.y = 0;
            windows.addView(marks, p);
        }
        if (mark.optString("verb").equals("clear")) {
            marks.all.clear();
        } else {
            marks.all.add(mark);
        }
        marks.invalidate();
    }

    private void remove(View v) {
        if (v != null) {
            windows.removeView(v);
        }
    }

    private int dp(int n) {
        return Math.round(n * context.getResources().getDisplayMetrics().density);
    }

    private LayoutParams params(int gravity) {
        LayoutParams p = new LayoutParams(
                LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT,
                LayoutParams.TYPE_ACCESSIBILITY_OVERLAY, LayoutParams.FLAG_NOT_FOCUSABLE, PixelFormat.TRANSLUCENT);
        p.gravity = gravity;
        p.y = dp(8);
        return p;
    }

    private LinearLayout box(int orientation) {
        LinearLayout l = new LinearLayout(context);
        l.setOrientation(orientation);
        l.setGravity(Gravity.CENTER_VERTICAL);
        l.setPadding(dp(16), dp(8), dp(16), dp(8));
        GradientDrawable back = new GradientDrawable();
        back.setColor(0xF0101418);
        back.setCornerRadius(dp(20));
        l.setBackground(back);
        return l;
    }

    private TextView text(String s) {
        TextView t = new TextView(context);
        t.setText(s);
        t.setTextColor(Color.WHITE);
        t.setTextSize(15);
        return t;
    }

    private Button button(int label, View.OnClickListener onClick) {
        Button b = new Button(context);
        b.setText(label);
        b.setOnClickListener(onClick);
        return b;
    }

    /** Guide's drawings; places are fractions of the whole screen. */
    private static final class Marks extends View {
        final List<JSONObject> all = new ArrayList<>();
        private final Paint pen = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint words = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final float unit;

        Marks(Context context) {
            super(context);
            unit = context.getResources().getDisplayMetrics().density;
            pen.setColor(0xFFFF3B30);
            pen.setStyle(Paint.Style.STROKE);
            pen.setStrokeWidth(4 * unit);
            words.setColor(0xFFFF3B30);
            words.setTextSize(16 * unit);
            words.setFakeBoldText(true);
            words.setShadowLayer(3 * unit, 0, 0, Color.WHITE);
        }

        @Override
        protected void onDraw(Canvas c) {
            for (JSONObject m : all) {
                float x = at(m, "x", getWidth());
                float y = at(m, "y", getHeight());
                switch (m.optString("verb")) {
                    case "point" -> c.drawCircle(x, y, 22 * unit, pen);
                    case "circle" -> c.drawCircle(x, y, at(m, "r", getWidth()), pen);
                    case "highlight" -> c.drawRect(
                            x, y, x + at(m, "w", getWidth()), y + at(m, "h", getHeight()), pen);
                    case "arrow" -> {
                        x = at(m, "x2", getWidth());
                        y = at(m, "y2", getHeight());
                        arrow(c, at(m, "x1", getWidth()), at(m, "y1", getHeight()), x, y);
                    }
                    default -> {}
                }
                String label = m.optString("label");
                float left = Math.max(0, Math.min(x, getWidth() - words.measureText(label)));
                c.drawText(label, left, Math.max(words.getTextSize(), y - 28 * unit), words);
            }
        }

        private void arrow(Canvas c, float x1, float y1, float x2, float y2) {
            c.drawLine(x1, y1, x2, y2, pen);
            double angle = Math.atan2(y2 - y1, x2 - x1);
            for (double side : new double[] {2.6, -2.6}) {
                c.drawLine(x2, y2,
                        x2 + (float) (16 * unit * Math.cos(angle + side)),
                        y2 + (float) (16 * unit * Math.sin(angle + side)), pen);
            }
        }

        private static float at(JSONObject m, String key, int size) {
            return (float) (m.optDouble(key, 0) * size);
        }
    }
}
