import android.app.UiAutomation;
import android.view.accessibility.AccessibilityNodeInfo;

import java.io.File;
import java.lang.reflect.Method;
import java.nio.file.Files;
import java.util.concurrent.TimeoutException;

// Does what "uiautomator dump" does, using its classes, but also reads a screen that never stops changing.
public final class ReadScreen {
    private static final String CORE = "com.android.uiautomator.core.";
    private static final long QUIET = 1000;
    private static final long PATIENCE = 3000;
    private static final int ROOT_ATTEMPTS = 10;

    public static void main(String[] args) throws Exception {
        Class<?> type = Class.forName(CORE + "UiAutomationShellWrapper");
        Object wrapper = type.getConstructor().newInstance();
        type.getMethod("connect").invoke(wrapper);
        try {
            UiAutomation automation = (UiAutomation) type.getMethod("getUiAutomation").invoke(wrapper);
            String state = "still";
            try {
                automation.waitForIdle(QUIET, PATIENCE);
            } catch (TimeoutException busy) {
                state = "changing";
            }
            System.out.println(dump(root(automation)));
            System.out.println("screen:" + state);
        } finally {
            type.getMethod("disconnect").invoke(wrapper);
        }
        System.exit(0);
    }

    private static AccessibilityNodeInfo root(UiAutomation automation) throws InterruptedException {
        for (int attempt = 0; attempt < ROOT_ATTEMPTS; attempt++) {
            AccessibilityNodeInfo root = automation.getRootInActiveWindow();
            if (root != null) {
                return root;
            }
            Thread.sleep(200);
        }
        throw new IllegalStateException("no window is active");
    }

    private static String dump(AccessibilityNodeInfo root) throws Exception {
        android.graphics.Rect bounds = new android.graphics.Rect();
        root.getBoundsInScreen(bounds);
        File file = File.createTempFile("phone-control", ".xml", new File("/data/local/tmp"));
        try {
            Method write = Class.forName(CORE + "AccessibilityNodeInfoDumper").getMethod("dumpWindowToFile",
                    AccessibilityNodeInfo.class, File.class, int.class, int.class, int.class);
            write.invoke(null, root, file, 0, bounds.right, bounds.bottom);
            return new String(Files.readAllBytes(file.toPath()), "UTF-8");
        } finally {
            file.delete();
        }
    }
}
