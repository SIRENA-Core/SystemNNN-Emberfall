package com.emberfall.smoke;

import android.app.Activity;
import android.os.Bundle;
import android.util.Log;
import android.widget.TextView;

/**
 * Phase 0 smoke activity: loads the Rust cdylib (libsystemnnn.so) and calls the
 * two JNI shims that exercise the C++ static libraries behind the C ABI.
 */
public class Smoke extends Activity {
    private static final String TAG = "EmberfallSmoke";

    static {
        System.loadLibrary("systemnnn");
    }

    public static native int nativeAbiVersion();

    public static native int nativeRuntimeProbe(String path);

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        String message;
        try {
            int abi = nativeAbiVersion();
            int probe = nativeRuntimeProbe(getFilesDir().getAbsolutePath());
            message = "abi=" + abi + " probe=" + probe;
        } catch (Throwable error) {
            message = "error=" + error;
        }

        Log.i(TAG, message);

        TextView view = new TextView(this);
        view.setText(message);
        setContentView(view);
    }
}
