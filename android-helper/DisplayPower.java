import android.os.Build;
import android.os.IBinder;
import android.system.Os;

import java.lang.reflect.Method;

// Turns the panel off without putting the phone to sleep, the way scrcpy does.
final class DisplayPower {
    private static final int OFF = 0;
    private static final int NORMAL = 2;

    private static Class<?> displays;

    static void set(boolean on) throws ReflectiveOperationException {
        Class<?> surfaces = Class.forName("android.view.SurfaceControl");
        if (displays == null) {
            displays = Build.VERSION.SDK_INT >= 34 ? displayControl() : surfaces;
        }
        Method token = displays.getMethod("getPhysicalDisplayToken", long.class);
        Method setMode = surfaces.getMethod("setDisplayPowerMode", IBinder.class, int.class);
        for (long id : (long[]) displays.getMethod("getPhysicalDisplayIds").invoke(null)) {
            setMode.invoke(null, token.invoke(null, id), on ? NORMAL : OFF);
        }
    }

    // Android 14 moved these methods into the system server's own code.
    private static Class<?> displayControl() throws ReflectiveOperationException {
        ClassLoader loader = (ClassLoader) Class.forName("com.android.internal.os.ClassLoaderFactory")
                .getDeclaredMethod("createClassLoader", String.class, String.class, String.class, ClassLoader.class,
                        int.class, boolean.class, String.class)
                .invoke(null, Os.getenv("SYSTEMSERVERCLASSPATH"), null, null, ClassLoader.getSystemClassLoader(), 0,
                        true, null);
        Class<?> control = loader.loadClass("com.android.server.display.DisplayControl");
        Method load = Runtime.class.getDeclaredMethod("loadLibrary0", Class.class, String.class);
        load.setAccessible(true);
        load.invoke(Runtime.getRuntime(), control, "android_servers");
        return control;
    }
}
