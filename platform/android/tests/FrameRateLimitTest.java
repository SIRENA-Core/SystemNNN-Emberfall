package com.tyranor.runtime.systemnnn;

/** Deterministic worker-clock tests. No device timing or real sleeps. */
public final class FrameRateLimitTest {
    private static final long MS=1_000_000L;
    private static void check(boolean ok,String message){
        if(!ok)throw new AssertionError(message);
    }
    public static void main(String[] args){
        for(String value:new String[]{null,"","AUTO","0","-1","030","30 FPS","45","144","2147483648"})
            check(FrameRateLimit.parse(value)==0,"invalid FPS: "+value);
        for(int fps:new int[]{30,60,90,120}){
            check(FrameRateLimit.parse(Integer.toString(fps))==fps,"parse "+fps);
            FrameRateLimit clock=new FrameRateLimit(fps,null,()->false);
            long now=1000*MS;
            check(clock.delayMillis(now)==0,"first frame delayed");
            for(int frame=0;frame<fps*10;frame++){
                check(clock.delayMillis(now)==0,"missed deadline");
                clock.submitted(now);
                long delay=clock.delayMillis(now);
                check(delay>=1000/fps&&delay<=(1000+fps-1)/fps,"bunched frames");
                check(clock.delayMillis(now+(delay-1)*MS)==1,"early callback");
                now+=delay*MS;
            }
            check(now>=11000*MS&&now<=11001*MS,"cadence drift "+fps+" "+now);
            now+=250*MS;
            clock.submitted(now);
            check(clock.delayMillis(now)==(1000+fps-1)/fps,"stall repaid in a burst");
            clock.reset();
            check(clock.delayMillis(now)==0,"old surface blocked first frame");
            int[] draws={0};
            FrameRateLimit idle=new FrameRateLimit(fps,null,()->{draws[0]++;return false;});
            idle.request();
            idle.request();
            check(draws[0]==2,"an idle or missing plane consumed a slot");
        }
        System.out.println("PASS AUTO, 30/60/90/120 pacing, no drift, recovery, surface reset and pending UI");
    }
}
