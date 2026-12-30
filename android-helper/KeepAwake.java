import android.content.Context;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;

import java.io.IOException;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

public final class KeepAwake {
    private static final int RENEW = 'r';
    private static final int DARK = 'd';
    private static final int LIT = 'l';
    private static final int END = -1;

    private static boolean isDark;

    @SuppressWarnings("deprecation")
    public static void main(String[] args) throws Exception {
        long patience = Long.parseLong(args[0]);
        Looper.prepareMainLooper();
        PowerManager power = (PowerManager) ShellContext.create().getSystemService(Context.POWER_SERVICE);
        PowerManager.WakeLock lock = power.newWakeLock(PowerManager.SCREEN_DIM_WAKE_LOCK, "phone-control:awake");
        lock.setReferenceCounted(false);

        BlockingQueue<Integer> commands = new LinkedBlockingQueue<>();
        new Thread(() -> read(commands)).start();
        long renewed = SystemClock.elapsedRealtime();
        while (true) {
            Integer command = commands.poll(patience, TimeUnit.MILLISECONDS);
            if (command == null || command == END) {
                // A phone that was locked in the meantime manages its own display.
                if (isDark && power.isInteractive()) {
                    setDisplay(true);
                }
                isDark = false;
                if (command != null) {
                    // The phone may only have changed from USB to Wi-Fi, so keep it awake until the time is up.
                    Thread.sleep(Math.max(0, renewed + patience - SystemClock.elapsedRealtime()));
                    System.exit(0);
                }
                lock.release();
            } else if (command == RENEW) {
                renewed = SystemClock.elapsedRealtime();
                lock.acquire();
            } else if (command == DARK || command == LIT) {
                if (power.isInteractive()) {
                    System.out.println(setDisplay(command == LIT) ? "done" : "failed");
                } else {
                    System.out.println("asleep");
                }
            }
        }
    }

    private static void read(BlockingQueue<Integer> commands) {
        int command;
        do {
            try {
                command = System.in.read();
            } catch (IOException disconnected) {
                command = END;
            }
            commands.add(command);
        } while (command != END);
    }

    private static boolean setDisplay(boolean on) {
        try {
            DisplayPower.set(on);
            isDark = !on;
            return true;
        } catch (ReflectiveOperationException | LinkageError error) {
            System.err.println(error.getCause() == null ? error : error.getCause());
            return false;
        }
    }
}
