package com.tyranor.runtime.systemnnn;

import android.os.Handler;
import java.util.function.BooleanSupplier;

/** Limits presentation only. VM steps, input and audio never wait for a frame slot. */
final class FrameRateLimit implements Runnable {
    static final String[] VALUES={"AUTO","30","60","90","120"};
    static final String PREFERENCE="androidFpsLimit";

    static int parse(String value){
        for(int i=1;i<VALUES.length;i++)if(VALUES[i].equals(value))return Integer.parseInt(value);
        return 0;
    }
    static String label(int fps){return fps==0?"AUTO":fps+" FPS";}

    private final Handler handler;
    private final BooleanSupplier present;
    private final long interval;
    private long deadline;
    private boolean queued;

    FrameRateLimit(int fps,Handler handler,BooleanSupplier present){
        this.handler=handler;
        this.present=present;
        interval=(1_000_000_000L+fps-1)/fps;
    }
    void reset(){
        if(queued)handler.removeCallbacks(this);
        queued=false;
        deadline=0;
    }
    void request(){
        if(!queued)run();
    }
    @Override public void run(){
        queued=false;
        long start=System.nanoTime();
        long delay=delayMillis(start);
        if(delay>0){
            queued=handler.postDelayed(this,delay);
            return;
        }
        // Draw the latest complete state. Idle frames and missing UI planes
        // must leave the slot available for an arriving dialogue raster.
        // Composition time is part of the frame period, not extra delay.
        if(present.getAsBoolean())submitted(start);
    }
    long delayMillis(long now){
        return now>=deadline?0:(deadline-now+999_999L)/1_000_000L;
    }
    void submitted(long start){
        // Carry sub-millisecond rounding, never repay a stall with a burst.
        if(deadline==0||start<deadline||start-deadline>=1_000_000L)deadline=start;
        deadline+=interval;
    }
}
