package com.tyranor.runtime.systemnnn;

import android.util.JsonReader;
import android.util.JsonToken;
import java.io.IOException;
import java.io.StringReader;
import java.nio.charset.StandardCharsets;

/** Per-launch overrides from the v1 APK module contract. Never write these to player defaults. */
final class TynModuleSettings {
    private static final int MAX_PAYLOAD_BYTES=48*1024;
    final boolean fullscreen,analyzeExecutable,debugMode;
    final int readingSize,fpsLimit;

    private TynModuleSettings(boolean fullscreen,int readingSize,int fpsLimit,boolean analyzeExecutable,boolean debugMode){
        this.fullscreen=fullscreen;
        this.readingSize=readingSize;
        this.fpsLimit=fpsLimit;
        this.analyzeExecutable=analyzeExecutable;
        this.debugMode=debugMode;
    }

    /** Missing and unsupported payloads retain standalone or legacy host behavior. */
    static TynModuleSettings parse(String json){
        if(json==null||json.length()>MAX_PAYLOAD_BYTES||
                json.getBytes(StandardCharsets.UTF_8).length>MAX_PAYLOAD_BYTES)return null;
        try(JsonReader in=new JsonReader(new StringReader(json))){
            boolean supported=false;
            TynModuleSettings settings=null;
            in.beginObject();
            while(in.hasNext()){
                String key=in.nextName();
                if(key.equals("version")){
                    if(in.peek()!=JsonToken.NUMBER||!"1".equals(in.nextString())||supported)return null;
                    supported=true;
                }else if(key.equals("values")){
                    if(settings!=null)return null;
                    settings=readValues(in);
                }else in.skipValue();
            }
            in.endObject();
            return supported&&in.peek()==JsonToken.END_DOCUMENT?settings:null;
        }catch(IOException|IllegalStateException|IllegalArgumentException invalid){return null;}
    }

    private static TynModuleSettings readValues(JsonReader in)throws IOException{
        boolean fullscreen=true,analyze=true,debug=false;
        int reading=PlayerSettings.DEFAULT_READING_SIZE,fpsLimit=0;
        in.beginObject();
        while(in.hasNext()){
            String key=in.nextName();
            if(key.equals("readingSize")&&in.peek()==JsonToken.STRING){
                String value=in.nextString();
                for(int size:PlayerSettings.READING_SIZES)if(Integer.toString(size).equals(value))reading=size;
            }else if(key.equals("fpsLimit")&&in.peek()==JsonToken.STRING){
                fpsLimit=FrameRateLimit.parse(in.nextString());
            }else if(in.peek()==JsonToken.BOOLEAN){
                boolean value=in.nextBoolean();
                switch(key){
                    case "fullscreen":fullscreen=value;break;
                    case "exeAnalysis":analyze=value;break;
                    case "debugMode":debug=value;break;
                }
            }else in.skipValue();
        }
        in.endObject();
        return new TynModuleSettings(fullscreen,reading,fpsLimit,analyze,debug);
    }
}
