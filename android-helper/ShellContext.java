import android.content.AttributionSource;
import android.content.Context;
import android.content.ContextWrapper;

// Android's services reject callers whose package does not match the shell's uid.
final class ShellContext extends ContextWrapper {
    private static final int SHELL_UID = 2000;
    private static final String SHELL_PACKAGE = "com.android.shell";

    private ShellContext(Context base) {
        super(base);
    }

    static Context create() throws Exception {
        Class<?> type = Class.forName("android.app.ActivityThread");
        Object thread = type.getMethod("systemMain").invoke(null);
        return new ShellContext((Context) type.getMethod("getSystemContext").invoke(thread));
    }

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
}
