package com.tyranor.runtime.systemnnn;

import android.content.Context;
import android.content.res.Resources;
import android.graphics.drawable.GradientDrawable;
import android.graphics.Typeface;
import android.os.SystemClock;
import android.text.SpannableStringBuilder;
import android.text.Spanned;
import android.text.TextUtils;
import android.text.style.ForegroundColorSpan;
import android.text.style.RelativeSizeSpan;
import android.text.style.StyleSpan;
import android.widget.TextView;
import java.util.Locale;
import java.util.StringJoiner;

/** A passive overlay outside the game framebuffer and PC save thumbnails. */
final class GameDebugOverlay extends TextView {
    static final String EXTRA="systemnnn.debug_mode";
    private static final String GAP="  ·  ";
    private static final String[] BACKENDS={"","CPU","Vulkan","GLES","wgpu"};
    private final String[] labels,states;
    private final FrameMeter meter=new FrameMeter();

    /** UI thread only. Count each draw once even if several textures changed. */
    static final class FrameMeter {
        private long lastDraw=-1,previous=-1,start=-1;
        private int frames,previousFrames;
        private double fps=-1;

        void reset(){
            lastDraw=previous=start=-1;
            frames=previousFrames=0;
            fps=-1;
        }
        void frame(long drawingTime){
            if(drawingTime==lastDraw)return;
            lastDraw=drawingTime;
            frames++;
        }
        double sample(long now){
            if(start<0||now<start){
                reset();
                start=now;
                return fps;
            }
            if(now==start)return fps;
            // Smooth two consecutive HUD samples, using their actual elapsed time.
            long elapsed=now-(previous<0?start:previous);
            fps=(frames+previousFrames)*1000.0/elapsed;
            previous=start;
            previousFrames=frames;
            start=now;
            frames=0;
            return fps;
        }
    }

    // The standalone APK is linked directly with aapt2 and can be installed
    // with a different test application ID. Resolve resources once at startup.
    private static int id(Context context,String type,String name){
        Resources res=context.getResources();
        int icon=context.getApplicationInfo().icon;
        String owner=icon==0?context.getPackageName():res.getResourcePackageName(icon);
        return res.getIdentifier(name,type,owner);
    }
    static int labelId(Context context,String name){
        return id(context,"string",name);
    }

    GameDebugOverlay(Context context){
        super(context);
        labels=strings(context,"systemnnn_debug_lines");
        states=strings(context,"systemnnn_debug_states");
        float dp=getResources().getDisplayMetrics().density;
        GradientDrawable background=new GradientDrawable();
        background.setColor(0xd4121821);
        background.setCornerRadius(8*dp);
        setBackground(background);
        int x=Math.round(10*dp),y=Math.round(7*dp);
        setPadding(x,y,x,y);
        setTextSize(11);
        setTextColor(0xffe1e7ef);
        setFontFeatureSettings("tnum");
        setLineSpacing(2*dp,1);
        setIncludeFontPadding(false);
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        setClickable(false);
        setFocusable(false);
        setVisibility(GONE);
    }

    @Override public boolean dispatchTouchEvent(android.view.MotionEvent event){return false;}
    void hide(){
        meter.reset();
        setVisibility(GONE);
    }
    void frame(long drawingTime){meter.frame(drawingTime);}
    private static String[] strings(Context context,String name){
        int array=id(context,"array",name);
        return array==0?new String[0]:context.getResources().getStringArray(array);
    }
    private static boolean validRender(int[] r){
        if(r==null||r.length!=8||r[0]>=BACKENDS.length||(r[0]>0&&r[1]==0))return false;
        for(int value:r)if(value<0)return false;
        return true;
    }
    static String rateLine(String[] labels,int fpsLimit,double fps){
        if(labels.length<2)return "";
        String current=fps<0?"—":String.format(Locale.ROOT,"%.1f",fps);
        String cap=fpsLimit==0?"AUTO":Integer.toString(fpsLimit);
        return String.format(Locale.ROOT,labels[0],current)+GAP+String.format(Locale.ROOT,labels[1],cap);
    }
    static String describe(String[] labels,String[] states,int[] s,int[] r,String script,String bgm,
                           int readingSize,int fpsLimit,double fps){
        if(labels.length<8||states.length<14||s==null||s.length<16)return "";
        boolean renderer=validRender(r);
        StringBuilder text=new StringBuilder(rateLine(labels,fpsLimit,fps));
        if(renderer&&r[0]!=0)text.append(GAP).append(BACKENDS[r[0]]);
        text.append('\n').append(s[3]).append('×').append(s[4]).append(GAP)
            .append(String.format(Locale.ROOT,labels[2],s[5],s[6]));
        if(readingSize>0)text.append(GAP).append(String.format(Locale.ROOT,labels[3],readingSize));

        // The logo, opening and title run background scripts with their own waits.
        int state=s[0]>=0&&s[0]<=NativeGame.NATIVE_PANEL?s[0]:0;
        if(s[2]>=2&&s[2]<=4)state=11+(s[2]-2);
        text.append('\n').append(states[state]);
        if(script!=null&&!script.isEmpty())text.append(GAP).append(file(script)).append(" @").append(s[1]);
        StringJoiner detail=new StringJoiner(GAP);
        if(bgm!=null&&!bgm.isEmpty())detail.add("BGM "+file(bgm));
        if(s[12]>0)detail.add(String.format(Locale.ROOT,labels[4],s[12]));
        if(s[13]>0)detail.add(String.format(Locale.ROOT,labels[5],s[13]));
        if(s[14]>0)detail.add(String.format(Locale.ROOT,labels[6],s[14]));
        if(renderer&&r[5]>0)detail.add(String.format(Locale.ROOT,labels[7],r[5]));
        if(detail.length()>0)text.append('\n').append(detail);
        return text.toString();
    }
    private static String file(String name){
        if(name==null||name.isEmpty())return "—";
        String value=name.substring(Math.max(name.lastIndexOf('/'),name.lastIndexOf('\\'))+1)
                .replace('\r',' ').replace('\n',' ').replace('\t',' ');
        return value.codePointCount(0,value.length())>24?value.substring(0,value.offsetByCodePoints(0,23))+"…":value;
    }
    void update(int[] state,int[] render,String script,String bgm,int size,int fpsLimit,boolean compact){
        double fps=meter.sample(SystemClock.uptimeMillis());
        String text=compact?rateLine(labels,fpsLimit,fps):describe(labels,states,state,render,script,bgm,size,fpsLimit,fps);
        if(text.isEmpty()){hide();return;}
        int width=getParent() instanceof android.view.View?((android.view.View)getParent()).getWidth():0;
        width-=getPaddingLeft()+getPaddingRight();
        if(getLayoutParams() instanceof android.view.ViewGroup.MarginLayoutParams){
            android.view.ViewGroup.MarginLayoutParams p=(android.view.ViewGroup.MarginLayoutParams)getLayoutParams();
            width-=p.leftMargin+p.rightMargin;
        }
        if(width<=0)return;
        SpannableStringBuilder lines=new SpannableStringBuilder();
        for(String line:text.split("\n")){
            if(lines.length()>0)lines.append('\n');
            CharSequence row=line;
            if(lines.length()==0){
                SpannableStringBuilder header=new SpannableStringBuilder(line);
                int end=line.indexOf(GAP);
                header.setSpan(new ForegroundColorSpan(0xff80f5d0),0,end,Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                header.setSpan(new StyleSpan(Typeface.BOLD),0,end,Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                header.setSpan(new RelativeSizeSpan(1.15f),0,end,Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                row=header;
            }
            lines.append(TextUtils.ellipsize(row,getPaint(),width,TextUtils.TruncateAt.END));
        }
        if(!TextUtils.equals(getText(),lines))setText(lines);
        if(getVisibility()!=VISIBLE)setVisibility(VISIBLE);
    }
}
