package com.tyranor.runtime.systemnnn;

import android.content.Context;
import android.content.res.Resources;
import android.graphics.Color;
import android.graphics.Typeface;
import android.text.TextUtils;
import android.widget.TextView;
import java.util.Locale;

/** A passive overlay outside the game framebuffer and PC save thumbnails. */
final class GameDebugOverlay extends TextView {
    static final String EXTRA="systemnnn.debug_mode";
    private static final String[] WAITS={
        "RUNNING","DRAW","OVERRAP","DIALOGUE","CHOICE","END","ERROR","MOVIE","PLACE","MODAL","NATIVE_PANEL"
    };
    private final String[] labels;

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
        int array=id(context,"array","systemnnn_debug_lines");
        labels=array==0?new String[0]:getResources().getStringArray(array);
        int inset=Math.round(6*getResources().getDisplayMetrics().density);
        setPadding(inset,inset,inset,inset);
        setTextSize(11);
        setTypeface(Typeface.MONOSPACE);
        setTextColor(Color.WHITE);
        setBackgroundColor(0xcc151515);
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        setClickable(false);
        setFocusable(false);
        setVisibility(GONE);
    }

    @Override public boolean dispatchTouchEvent(android.view.MotionEvent event){return false;}
    static String describe(String[] labels,int[] s,int[] r,String script,String bgm,int textWidth,int readingSize,int fpsLimit){
        if(labels.length<9||s==null||s.length<16)return "";
        String wait=s[0]>=0&&s[0]<WAITS.length?WAITS[s[0]]:Integer.toString(s[0]);
        String source=s[9]>=0&&s[9]<3?labels[6+s[9]]:"—";
        String base=String.join("\n",
            String.format(Locale.ROOT,labels[0],file(script),s[1],wait,s[2],s[15]),
            String.format(Locale.ROOT,labels[1],s[3],s[4],s[5],s[6],s[7],FrameRateLimit.label(fpsLimit)),
            String.format(Locale.ROOT,labels[2],s[8],source,s[10],quantity(s[11]," B")),
            String.format(Locale.ROOT,labels[3],file(bgm),s[12],s[13],s[14]));
        if(textWidth>0)base+="\n"+textWidth+" px · "+readingSize+"%";
        if(r==null||r.length!=8||r[0]>4||(r[0]>0&&r[1]==0))return base;
        for(int value:r)if(value<0)return base;
        String backend;
        switch(r[0]){
            case 1:backend="CPU";break;
            case 2:backend="Vulkan";break;
            case 3:backend="GLES";break;
            case 4:backend="wgpu";break;
            default:backend="—";
        }
        return String.join("\n",base,
            String.format(Locale.ROOT,labels[4],backend,r[1],r[6]/1000.0,r[5]),
            String.format(Locale.ROOT,labels[5],r[2],r[3],r[4],r[7]));
    }
    private static String quantity(int value,String unit){return value>0?value+unit:"—";}
    private static String file(String name){
        if(name==null||name.isEmpty())return "—";
        String value=name.substring(Math.max(name.lastIndexOf('/'),name.lastIndexOf('\\'))+1)
                .replace('\r',' ').replace('\n',' ').replace('\t',' ');
        return value.codePointCount(0,value.length())>24?value.substring(0,value.offsetByCodePoints(0,23))+"…":value;
    }
    void update(int[] state,int[] render,String script,String bgm,int textWidth,int size,int fpsLimit){
        String text=describe(labels,state,render,script,bgm,textWidth,size,fpsLimit);
        if(text.isEmpty()){setVisibility(GONE);return;}
        int width=getParent() instanceof android.view.View?((android.view.View)getParent()).getWidth():0;
        width-=getPaddingLeft()+getPaddingRight();
        if(width<=0)return;
        StringBuilder lines=new StringBuilder();
        for(String line:text.split("\n")){
            if(lines.length()>0)lines.append('\n');
            lines.append(TextUtils.ellipsize(line,getPaint(),width,TextUtils.TruncateAt.END));
        }
        if(!TextUtils.equals(getText(),lines))setText(lines.toString());
        if(getVisibility()!=VISIBLE)setVisibility(VISIBLE);
    }
}
