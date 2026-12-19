package com.tyranor.runtime.systemnnn;

import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.Scanner;
import java.util.zip.ZipFile;
import org.json.JSONArray;
import org.json.JSONObject;

/** Run with the player APK on the Android class path to exercise the platform JSON reader. */
public final class TynModuleSettingsProbe {
    private static void check(boolean ok,String message){
        if(!ok)throw new AssertionError(message);
    }
    private static void verify(JSONObject values,boolean full,int size,boolean exe,boolean debug)throws Exception{
        String body=new JSONObject().put("values",values).put("version",1).toString();
        TynModuleSettings result=TynModuleSettings.parse(body);
        check(result!=null&&result.fullscreen==full&&result.readingSize==size&&
                result.analyzeExecutable==exe&&result.debugMode==debug,body);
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
        JSONArray sizes=null;
        for(int i=0;i<items.length();i++){
            JSONObject item=items.getJSONObject(i);
            String key=item.getString("key");
            defaults.put(key,item.get("default"));
            if(key.equals("readingSize"))sizes=item.getJSONArray("options");
        }
        check(defaults.length()==4&&sizes!=null&&sizes.length()==PlayerSettings.READING_SIZES.length,"descriptor");
        verify(defaults,true,85,true,false);
        for(int i=0;i<sizes.length();i++){
            int size=PlayerSettings.READING_SIZES[i];
            String option=sizes.getJSONObject(i).getString("value");
            check(option.equals(Integer.toString(size)),"declared size");
            verify(new JSONObject().put("readingSize",option).put("fullscreen",false)
                    .put("exeAnalysis",false).put("debugMode",true),false,size,false,true);
        }
        verify(new JSONObject("{\"fullscreen\":\"false\",\"exeAnalysis\":0,\"readingSize\":115,"+
                "\"extra\":{\"items\":[false]},\"debugMode\":true}"),true,85,true,true);
        verify(new JSONObject().put("readingSize","119"),true,85,true,false);
        for(String invalid:new String[]{null,"","[]","{","{\"version\":2,\"values\":{}}",
                "{\"version\":\"1\",\"values\":{}}","{\"version\":1,\"values\":[]}","{\"version\":1}",
                "{\"version\":1,\"values\":{}}junk",new String(new char[49*1024])})
            check(TynModuleSettings.parse(invalid)==null,"invalid payload accepted");
        System.out.println("PASS TYN settings, reading sizes, defaults, invalid payloads and sav descriptor");
    }
}
