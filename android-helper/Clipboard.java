import android.content.AttributionSource;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.ContextWrapper;
import android.os.Handler;
import android.os.Looper;
import android.os.PersistableBundle;
import android.util.Base64;

import java.nio.charset.StandardCharsets;

public final class Clipboard {
    private static final int SHELL_UID = 2000;
    private static final String SHELL_PACKAGE = "com.android.shell";
    private static final String SUPPRESS_OVERLAY = "com.android.systemui.SUPPRESS_CLIPBOARD_OVERLAY";

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        ClipboardManager clipboard = ClipboardManager.class
                .getDeclaredConstructor(Context.class, Handler.class)
                .newInstance(shellContext(), new Handler(Looper.getMainLooper()));

        ClipData previous = clipboard.getPrimaryClip();
        if (args.length == 0) {
            clipboard.clearPrimaryClip();
        } else {
            clipboard.setPrimaryClip(textClip(new String(Base64.decode(args[0], 0), StandardCharsets.UTF_8)));
        }

        CharSequence text = previous == null || previous.getItemCount() == 0 ? null : previous.getItemAt(0).getText();
        System.out.println("previous:" + (text == null
                ? ""
                : Base64.encodeToString(text.toString().getBytes(StandardCharsets.UTF_8), Base64.NO_WRAP)));
        System.exit(0);
    }

    private static ClipData textClip(String text) {
        ClipData clip = ClipData.newPlainText(null, text);
        PersistableBundle extras = new PersistableBundle();
        extras.putBoolean(SUPPRESS_OVERLAY, true);
        clip.getDescription().setExtras(extras);
        return clip;
    }

    private static Context shellContext() throws Exception {
        Class<?> type = Class.forName("android.app.ActivityThread");
        Object thread = type.getMethod("systemMain").invoke(null);
        Context system = (Context) type.getMethod("getSystemContext").invoke(thread);
        // The clipboard service rejects callers whose package does not match the shell's uid.
        return new ContextWrapper(system) {
            @Override
            public String getPackageName() {
                return SHELL_PACKAGE;
            }

            @Override
            public String getOpPackageName() {
                return SHELL_PACKAGE;
            }

            @Override
            public AttributionSource getAttributionSource() {
                return new AttributionSource.Builder(SHELL_UID).setPackageName(SHELL_PACKAGE).build();
            }
        };
    }
}
