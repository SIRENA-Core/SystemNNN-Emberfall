package com.tyranor.runtime.systemnnn;

/** Worker-owned manual input for one dialogue frame on one surface. */
final class DialogueAdvance<F> {
    enum Action { IGNORE, REVEAL, ADVANCE }

    private F line;
    private long surface,submittedAt,requestedAt,redrawAt;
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
        // A tap made while printing cannot turn into an advance while waiting
        // on the worker. A distinct second tap can follow a manual reveal.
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
        return key==null||key.length<8?0:((long)key[7]<<32)|(key[6]&0xffffffffL);
    }
    void submitted(long timestamp,int[] presented,int[] expected){
        // Keep the first complete frame. A blinking cursor may publish newer
        // frames faster than the texture consumer catches up.
        if(needsSubmission()&&timestamp>0&&DialogueLayout.completeDialogue(presented,expected))submittedAt=timestamp;
    }

    boolean take(F target,long binding,long textureTimestamp,long callbackAt){
        if(!pending||target!=line||binding!=surface||submittedAt==0)return false;
        // A driver may return zero or a different time base. A timeout alone
        // cannot advance text: require a TextureView update after the repaint
        // request and after the complete native submission on this surface.
        boolean consumed=textureTimestamp>=submittedAt&&textureTimestamp<=callbackAt;
        if(!consumed&&(redrawAt==0||callbackAt<=redrawAt||callbackAt<submittedAt))return false;
        pending=false;
        return true;
    }

    boolean needsRedraw(long now,long requestNanos){
        if(!pending||redrawAt!=0||now-requestedAt<DialogueLayout.PLANE_GATE_TIMEOUT_MS)return false;
        redrawAt=requestNanos;
        return true;
    }
}
