import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import android.os.PersistableBundle;
import android.util.Base64;

import java.nio.charset.StandardCharsets;

public final class Clipboard {
    private static final String SUPPRESS_OVERLAY = "com.android.systemui.SUPPRESS_CLIPBOARD_OVERLAY";

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        ClipboardManager clipboard = ClipboardManager.class
                .getDeclaredConstructor(Context.class, Handler.class)
                .newInstance(ShellContext.create(),new Handler(Looper.getMainLooper()));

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
}
