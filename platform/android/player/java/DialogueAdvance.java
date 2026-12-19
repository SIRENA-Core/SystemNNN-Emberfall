package com.tyranor.runtime.systemnnn;

/** Worker-owned manual input for one line on one Surface generation. */
final class DialogueAdvance<F> {
    enum Action { IGNORE, REVEAL, ADVANCE }

    private F line;
    private long surface,submittedAt,requestedAt,redrawAt,textureAtRedraw;
    private boolean revealRequested,pending;
    private int x,y;

    void reset(F line,long surface){
        this.line=line;
        this.surface=surface;
        submittedAt=redrawAt=0;
        revealRequested=pending=false;
    }

    void refresh(F previous,F replacement,long binding){
        if(previous!=null&&line==previous&&surface==binding)line=replacement;
        else reset(replacement,binding);
    }

    Action tap(F target,long binding,boolean completeAtTap,boolean completeNow,int x,int y,long now){
        if(target==null||line!=target||binding==0||surface!=binding||pending)return Action.IGNORE;
        // A tap made while printing stays a reveal even if the worker
        // finishes the line before processing it. A second tap is distinct.
        if(!completeNow||(!completeAtTap&&!revealRequested)){
            revealRequested=true;
            return Action.REVEAL;
        }
        this.x=x;
        this.y=y;
        requestedAt=now;
        redrawAt=0;
        pending=true;
        return Action.ADVANCE;
    }

    boolean pending(){return pending;}
    int x(){return x;}
    int y(){return y;}
    boolean needsSubmission(){return line!=null&&submittedAt==0;}
    static long submissionTime(int[] key){
        return key==null||key.length!=8?0:((long)key[7]<<32)|(key[6]&0xffffffffL);
    }
    void submitted(long timestamp,int[] presented,int[] expected){
        // Keep the first complete frame. A blinking cursor may publish newer
        // frames faster than the texture consumer catches up.
        if(needsSubmission()&&timestamp>0&&DialogueLayout.completeDialogue(presented,expected)){
            submittedAt=timestamp;
            redrawAt=0;
        }
    }

    boolean displayed(F target,long binding,long textureTimestamp,long callbackAt){
        if(target!=line||binding!=surface||submittedAt==0)return false;
        // A zero or foreign texture clock needs a new callback after the
        // requested repaint. Elapsed time alone never consumes a click.
        return textureSeen(submittedAt,textureTimestamp,callbackAt,redrawAt)||
            (redrawAt>0&&callbackAt>redrawAt&&textureTimestamp==textureAtRedraw);
    }

    static boolean textureSeen(long submitted,long texture,long callback,long confirmedPost){
        if(submitted<=0||callback<submitted)return false;
        if(texture>=submitted&&texture<=callback)return true;
        // A valid, slightly older buffer can still be in the queue. Only
        // fall back to callback time for an unusable SurfaceTexture clock.
        boolean foreign=texture<=0||texture>callback||submitted-texture>DialogueLayout.PLANE_GATE_TIMEOUT_MS*1_000_000L;
        return foreign&&confirmedPost>0&&callback>confirmedPost;
    }

    void redrawn(long posted,long previousTexture){
        if(redrawAt<0&&submittedAt>0&&posted>=submittedAt){
            redrawAt=posted;
            textureAtRedraw=previousTexture;
        }
    }

    boolean take(F target,long binding,long textureTimestamp,long callbackAt){
        if(!pending||!displayed(target,binding,textureTimestamp,callbackAt))return false;
        pending=false;
        return true;
    }

    boolean needsRedraw(long now,long requestNanos){
        if(redrawAt!=0)return false;
        if(pending){
            if(now-requestedAt<DialogueLayout.PLANE_GATE_TIMEOUT_MS)return false;
        }else if(submittedAt==0||requestNanos-submittedAt<DialogueLayout.PLANE_GATE_TIMEOUT_MS*1_000_000L)return false;
        redrawAt=-1; // A redraw request alone is not a successful post.
        return true;
    }
}
