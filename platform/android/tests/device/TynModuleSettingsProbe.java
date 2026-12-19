package com.tyranor.runtime.systemnnn;

import android.os.Handler;
import android.os.HandlerThread;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.Scanner;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.zip.ZipFile;
import org.json.JSONArray;
import org.json.JSONObject;

/** Run with the player APK on the Android class path to exercise the platform JSON reader. */
public final class TynModuleSettingsProbe {
    private static void check(boolean ok,String message){
        if(!ok)throw new AssertionError(message);
    }
    private static void verify(JSONObject values,boolean full,int size,int limit,boolean exe,boolean debug)throws Exception{
        String body=new JSONObject().put("values",values).put("version",1).toString();
        TynModuleSettings result=TynModuleSettings.parse(body);
        check(result!=null&&result.fullscreen==full&&result.readingSize==size&&
                result.fpsLimit==limit&&result.analyzeExecutable==exe&&result.debugMode==debug,body);
    }
    private static void verifyFrameQueue()throws Exception{
        HandlerThread worker=new HandlerThread("FrameLimitProbe");
        worker.start();
        try{
            Handler tasks=new Handler(worker.getLooper());
            AtomicInteger frames=new AtomicInteger();
            CountDownLatch done=new CountDownLatch(1);
            FrameRateLimit limit=new FrameRateLimit(30,tasks,()->{
                frames.incrementAndGet();
                return true;
            });
            tasks.post(()->{
                limit.request();
                limit.request();
                limit.reset(); // cancel the pending draw, as on Surface replacement
                limit.request();
                for(int i=0;i<100;i++)limit.request();
                tasks.postDelayed(done::countDown,100);
            });
            check(done.await(3,TimeUnit.SECONDS)&&frames.get()==3,"coalesced presentation or Surface reset");
        }finally{
            worker.quitSafely();
            worker.join(3000);
        }
    }
    public static void main(String[] args)throws Exception{
        JSONObject manifest;
        try(ZipFile apk=new ZipFile(args[0]);
            InputStream in=apk.getInputStream(apk.getEntry("res/raw/tyranor_runtime.json"));
            Scanner text=new Scanner(in,StandardCharsets.UTF_8.name()).useDelimiter("\\A")){
            manifest=new JSONObject(text.next());
        }
        JSONObject saves=manifest.getJSONObject("saves"),settings=manifest.getJSONObject("settings");
        check(saves.getInt("version")==1&&"sav".equals(saves.getString("directory")),"save directory");
        check(settings.getInt("version")==1,"settings protocol");
        JSONArray items=settings.getJSONArray("items");
        JSONObject defaults=new JSONObject();
        JSONArray sizes=null,limits=null;
        for(int i=0;i<items.length();i++){
            JSONObject item=items.getJSONObject(i);
            String key=item.getString("key");
            defaults.put(key,item.get("default"));
            if(key.equals("readingSize"))sizes=item.getJSONArray("options");
            if(key.equals("fpsLimit")){
                check(item.getString("type").equals("enum")&&item.getString("default").equals("AUTO"),"fps default");
                limits=item.getJSONArray("options");
            }
        }
        check(defaults.length()==5&&sizes!=null&&sizes.length()==PlayerSettings.READING_SIZES.length,"descriptor");
        verify(defaults,true,85,0,true,false);
        int[] fps={0,30,60,90,120};
        check(limits!=null&&limits.length()==fps.length,"fps options");
        for(int i=0;i<fps.length;i++){
            JSONObject option=limits.getJSONObject(i);
            String value=option.getString("value");
            check(value.equals(FrameRateLimit.VALUES[i])&&option.getString("title").equals(FrameRateLimit.label(fps[i])),"fps option");
            verify(new JSONObject().put("fpsLimit",value).put("debugMode",true),true,85,fps[i],true,true);
        }
        for(Object invalid:new Object[]{"", "0","-30","45","060","144",60,true,JSONObject.NULL,new JSONArray()})
            verify(new JSONObject().put("fpsLimit",invalid).put("readingSize","115"),true,115,0,true,false);
        for(int i=0;i<sizes.length();i++){
            int size=PlayerSettings.READING_SIZES[i];
            String option=sizes.getJSONObject(i).getString("value");
            check(option.equals(Integer.toString(size)),"declared size");
            verify(new JSONObject().put("readingSize",option).put("fullscreen",false)
                    .put("exeAnalysis",false).put("debugMode",true),false,size,0,false,true);
        }
        verify(new JSONObject("{\"fullscreen\":\"false\",\"exeAnalysis\":0,\"readingSize\":115,"+
                "\"extra\":{\"items\":[false]},\"debugMode\":true}"),true,85,0,true,true);
        verify(new JSONObject().put("readingSize","119"),true,85,0,true,false);
        for(String invalid:new String[]{null,"","[]","{","{\"version\":2,\"values\":{}}",
                "{\"version\":\"1\",\"values\":{}}","{\"version\":1,\"values\":[]}","{\"version\":1}",
                "{\"version\":1,\"values\":{}}junk",new String(new char[49*1024])})
            check(TynModuleSettings.parse(invalid)==null,"invalid payload accepted");
        verifyFrameQueue();
        System.out.println("PASS TYN settings, FPS limits, coalescing, Surface reset, reading sizes, defaults, invalid payloads and sav descriptor");
    }
}
