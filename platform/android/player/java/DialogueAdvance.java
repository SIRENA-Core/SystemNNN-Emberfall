package com.tyranor.runtime.systemnnn;

/** Worker-owned manual input for one dialogue frame on one surface. */
final class DialogueAdvance<F> {
    enum Action { IGNORE, REVEAL, ADVANCE }

    private F line;
    private long surface,submittedAt,requestedAt;
    private boolean revealRequested,pending,redrawRequested;
    private int x,y;

    void reset(F line,long surface){
        this.line=line;
        this.surface=surface;
        submittedAt=0;
        revealRequested=pending=redrawRequested=false;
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
        redrawRequested=false;
        pending=true;
        return Action.ADVANCE;
    }

    boolean pending(){return pending;}
    int x(){return x;}
    int y(){return y;}

    boolean needsSubmission(){return line!=null&&submittedAt==0;}
    void submitted(long timestamp,int[] presented,int[] expected){
        // Keep the first complete frame. A blinking cursor may publish newer
        // frames faster than the texture consumer catches up.
        if(needsSubmission()&&timestamp>0&&DialogueLayout.completeDialogue(presented,expected))submittedAt=timestamp;
    }

    boolean take(F target,long binding,long textureTimestamp){
        if(!pending||target!=line||binding!=surface||submittedAt==0||textureTimestamp<submittedAt)return false;
        pending=false;
        return true;
    }

    boolean needsRedraw(long now){
        if(!pending||redrawRequested||now-requestedAt<DialogueLayout.PLANE_GATE_TIMEOUT_MS)return false;
        redrawRequested=true;
        return true;
    }
}
