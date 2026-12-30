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
    private static final int KEPT_DARK = 'k';
    private static final int LIT = 'l';
    private static final int END = -1;

    private static final int ASLEEP = 3;
    private static final long TICK = 1000;

    private static boolean isDark;

    @SuppressWarnings("deprecation")
    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        PowerManager power = (PowerManager) ShellContext.create().getSystemService(Context.POWER_SERVICE);
        PowerManager.WakeLock lock = power.newWakeLock(PowerManager.SCREEN_DIM_WAKE_LOCK, "phone-control:awake");
        lock.setReferenceCounted(false);

        if (args[0].equals("forever")) {
            keepDark(power, lock);
        } else if (args[0].equals("light")) {
            System.out.println(answer(power, true));
        } else {
            serve(power, lock, Long.parseLong(args[0]));
        }
        System.exit(0);
    }

    private static void keepDark(PowerManager power, PowerManager.WakeLock lock) throws InterruptedException {
        lock.acquire();
        String answer = answer(power, false);
        System.out.println(answer);
        // The power button ends it.
        while (answer.equals("done") && power.isInteractive()) {
            Thread.sleep(TICK);
        }
    }

    private static String answer(PowerManager power, boolean on) {
        if (!power.isInteractive()) {
            return "asleep";
        }
        return setDisplay(on) ? "done" : "failed";
    }

    private static void serve(PowerManager power, PowerManager.WakeLock lock, long patience)
            throws InterruptedException {
        BlockingQueue<Integer> commands = new LinkedBlockingQueue<>();
        new Thread(() -> read(commands)).start();
        long deadline = SystemClock.elapsedRealtime() + patience;
        boolean isKept = false;
        boolean isConnected = true;
        while (true) {
            Integer command = commands.poll(TICK, TimeUnit.MILLISECONDS);
            if (command == null) {
                // The power button ends everything, and a sleeping phone manages its own display.
                if (!power.isInteractive()) {
                    System.exit(ASLEEP);
                }
                if (!isKept && lock.isHeld() && SystemClock.elapsedRealtime() >= deadline) {
                    light();
                    lock.release();
                }
                if (!isConnected && !lock.isHeld()) {
                    System.exit(0);
                }
            } else if (command == RENEW) {
                deadline = SystemClock.elapsedRealtime() + patience;
                lock.acquire();
            } else if (command == END) {
                light();
                // The phone may only have changed from USB to Wi-Fi, so keep it awake for a while.
                deadline = isKept ? SystemClock.elapsedRealtime() + patience : deadline;
                isKept = false;
                isConnected = false;
            } else {
                isKept = command == KEPT_DARK;
                System.out.println(answer(power, command == LIT));
            }
        }
    }

    private static void light() {
        if (isDark) {
            setDisplay(true);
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
