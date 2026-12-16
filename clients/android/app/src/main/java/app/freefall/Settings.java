package app.freefall;

import android.content.Context;
import android.content.SharedPreferences;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.util.Locale;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;
import org.json.JSONObject;

/** What the user chose. API keys are encrypted with a key that never leaves the Android Keystore. */
final class Settings {
    private static final String ALIAS = "freefall";

    private final Context context;
    private final SharedPreferences prefs;

    Settings(Context context) {
        this.context = context;
        prefs = context.getSharedPreferences("freefall", Context.MODE_PRIVATE);
    }

    String mode() {
        return prefs.getString("mode", "dry-run");
    }

    void setMode(String mode) {
        prefs.edit().putString("mode", mode).apply();
    }

    /** "vendor:model", for example "openrouter:some/model". */
    String provider() {
        return prefs.getString("provider", "");
    }

    void setProvider(String provider) {
        prefs.edit().putString("provider", provider.trim()).apply();
    }

    private String vendor() {
        return provider().split(":", 2)[0];
    }

    boolean hasKey() {
        return prefs.contains("key." + vendor());
    }

    void setKey(String key) throws Exception {
        Cipher c = Cipher.getInstance("AES/GCM/NoPadding");
        c.init(Cipher.ENCRYPT_MODE, secret());
        byte[] sealed = c.doFinal(key.trim().getBytes(StandardCharsets.UTF_8));
        String text = Base64.encodeToString(c.getIV(), Base64.NO_WRAP)
                + ":" + Base64.encodeToString(sealed, Base64.NO_WRAP);
        prefs.edit().putString("key." + vendor(), text).apply();
    }

    private String key() throws Exception {
        String text = prefs.getString("key." + vendor(), null);
        if (text == null) {
            return "";
        }
        String[] parts = text.split(":");
        Cipher c = Cipher.getInstance("AES/GCM/NoPadding");
        byte[] iv = Base64.decode(parts[0], Base64.NO_WRAP);
        c.init(Cipher.DECRYPT_MODE, secret(), new GCMParameterSpec(128, iv));
        return new String(c.doFinal(Base64.decode(parts[1], Base64.NO_WRAP)), StandardCharsets.UTF_8);
    }

    private static SecretKey secret() throws Exception {
        KeyStore store = KeyStore.getInstance("AndroidKeyStore");
        store.load(null);
        if (store.getKey(ALIAS, null) instanceof SecretKey known) {
            return known;
        }
        int purposes = KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT;
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        generator.init(new KeyGenParameterSpec.Builder(ALIAS, purposes)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .build());
        return generator.generateKey();
    }

    /** The brain's settings, with the key: never log or store this. */
    JSONObject forBrain() throws Exception {
        String key;
        try {
            key = key();
        } catch (GeneralSecurityException e) {
            // The keystore key is gone (a restored phone): ask for the API key again.
            prefs.edit().remove("key." + vendor()).apply();
            key = "";
        }
        JSONObject keys = new JSONObject();
        if (!key.isEmpty()) {
            keys.put(vendor(), key);
        }
        String language = Locale.getDefault().getLanguage();
        return Brain.json(
                "provider", provider(),
                "mode", mode(),
                "keys", keys,
                "language", language.equals("in") ? "id" : language,
                "data_dir", context.getFilesDir().getPath());
    }
}
