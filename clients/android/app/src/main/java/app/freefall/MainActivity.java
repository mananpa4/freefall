package app.freefall;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.os.Bundle;
import android.speech.RecognizerIntent;
import android.text.InputType;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.RadioButton;
import android.widget.RadioGroup;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;
import java.util.ArrayList;

/** Type or say a request, pick the mode, and set the model. */
public final class MainActivity extends Activity {
    private static final int SPEECH = 1;
    private static final String[] MODES = {"dry-run", "guide", "drive"};
    private static final int[] MODE_NAMES = {R.string.mode_dry_run, R.string.mode_guide, R.string.mode_drive};

    private Settings settings;
    private LinearLayout page;
    private Button turnOn;
    private EditText request;
    private EditText provider;
    private EditText key;
    private RadioGroup modes;
    private TextView log;

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        // The key is typed here: no screenshots, not even Freefall's own.
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        settings = new Settings(this);
        page = new LinearLayout(this);
        page.setOrientation(LinearLayout.VERTICAL);
        int pad = Math.round(16 * getResources().getDisplayMetrics().density);
        page.setPadding(pad, pad, pad, pad);

        turnOn = button(R.string.turn_on, v -> consent());
        request = field(R.string.request_hint, InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
        request.setImeOptions(EditorInfo.IME_ACTION_GO);
        request.setOnEditorActionListener((v, action, e) -> {
            start();
            return true;
        });
        button(R.string.start, v -> start());
        button(R.string.speak, v -> listen());

        label(R.string.mode);
        modes = new RadioGroup(this);
        for (int i = 0; i < MODES.length; i++) {
            RadioButton b = new RadioButton(this);
            b.setId(View.generateViewId());
            b.setText(MODE_NAMES[i]);
            b.setChecked(MODES[i].equals(settings.mode()));
            modes.addView(b);
        }
        modes.setOnCheckedChangeListener((group, id) -> {
            View picked = group.findViewById(id);
            if (picked != null) {
                pickMode(MODES[group.indexOfChild(picked)]);
            }
        });
        page.addView(modes);

        label(R.string.model);
        provider = field(R.string.model_hint, InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        provider.setText(settings.provider());
        key = field(R.string.key_hint, InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        key.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        button(R.string.save, v -> save());
        label(R.string.privacy);
        log = new TextView(this);
        log.setTextIsSelectable(true);
        page.addView(log);

        ScrollView scroll = new ScrollView(this);
        scroll.addView(page);
        scroll.setOnApplyWindowInsetsListener((v, insets) -> {
            android.graphics.Insets bars = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.ime());
            v.setPadding(bars.left, bars.top, bars.right, bars.bottom);
            return WindowInsets.CONSUMED;
        });
        setContentView(scroll);
        FreefallService.listener = line -> log.append(line + "\n");
    }

    @Override
    protected void onDestroy() {
        FreefallService.listener = line -> {};
        super.onDestroy();
    }

    @Override
    protected void onResume() {
        super.onResume();
        turnOn.setVisibility(FreefallService.get() == null ? View.VISIBLE : View.GONE);
    }

    /** What the service can see and do, before Android's own settings page. */
    private void consent() {
        new AlertDialog.Builder(this)
                .setMessage(R.string.service_about)
                .setNegativeButton(R.string.no, null)
                .setPositiveButton(R.string.turn_on, (d, w) ->
                        startActivity(new Intent(android.provider.Settings.ACTION_ACCESSIBILITY_SETTINGS)))
                .show();
    }

    private void pickMode(String mode) {
        if (!mode.equals("drive") || settings.mode().equals("drive")) {
            setMode(mode);
            return;
        }
        new AlertDialog.Builder(this)
                .setMessage(R.string.drive_about)
                .setNegativeButton(R.string.no, (d, w) -> checkDryRun())
                .setOnCancelListener(d -> checkDryRun())
                .setPositiveButton(R.string.yes, (d, w) -> setMode(mode))
                .show();
    }

    private void checkDryRun() {
        modes.check(modes.getChildAt(0).getId());
    }

    private void setMode(String mode) {
        settings.setMode(mode);
        renew();
    }

    private void save() {
        settings.setProvider(provider.getText().toString());
        String typed = key.getText().toString();
        try {
            if (!typed.isBlank()) {
                settings.setKey(typed);
                key.setText("");
            }
            toast(getString(R.string.saved));
        } catch (Exception e) {
            toast(e.getClass().getSimpleName());
        }
        renew();
    }

    private static void renew() {
        FreefallService service = FreefallService.get();
        if (service != null) {
            service.end();
        }
    }

    private void start() {
        String text = request.getText().toString().trim();
        FreefallService service = FreefallService.get();
        if (text.isEmpty()) {
            return;
        }
        if (service == null) {
            consent();
        } else if (settings.provider().isEmpty() || !settings.hasKey()) {
            toast(getString(R.string.need_model));
        } else {
            request.setText("");
            log.append("> " + text + "\n");
            service.ask(text);
            moveTaskToBack(true); // the task is about what was under this page
        }
    }

    private void listen() {
        Intent speech = new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
                .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
                .putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true);
        try {
            startActivityForResult(speech, SPEECH);
        } catch (ActivityNotFoundException e) {
            toast(getString(R.string.no_speech));
        }
    }

    @Override
    protected void onActivityResult(int code, int result, Intent data) {
        super.onActivityResult(code, result, data);
        if (code == SPEECH && result == RESULT_OK && data != null) {
            ArrayList<String> heard = data.getStringArrayListExtra(RecognizerIntent.EXTRA_RESULTS);
            if (heard != null && !heard.isEmpty()) {
                request.setText(heard.get(0)); // the user reads it before Start
            }
        }
    }

    private void toast(String text) {
        Toast.makeText(this, text, Toast.LENGTH_LONG).show();
    }

    private void label(int text) {
        TextView t = new TextView(this);
        t.setText(text);
        page.addView(t);
    }

    private Button button(int text, View.OnClickListener onClick) {
        Button b = new Button(this);
        b.setText(text);
        b.setOnClickListener(onClick);
        page.addView(b);
        return b;
    }

    private EditText field(int hint, int type) {
        EditText e = new EditText(this);
        e.setHint(hint);
        e.setInputType(type);
        page.addView(e);
        return e;
    }
}
