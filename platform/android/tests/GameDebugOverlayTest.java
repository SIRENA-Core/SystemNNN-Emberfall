package com.tyranor.runtime.systemnnn;

import java.nio.file.Path;
import java.nio.file.Paths;
import javax.xml.parsers.DocumentBuilderFactory;
import org.w3c.dom.NodeList;

public final class GameDebugOverlayTest {
    private static void check(boolean pass,String reason){
        if(!pass)throw new AssertionError(reason);
    }
    private static String[] labels(Path file,String name)throws Exception{
        NodeList arrays=DocumentBuilderFactory.newInstance().newDocumentBuilder()
            .parse(file.toFile()).getElementsByTagName("string-array");
        for(int j=0;j<arrays.getLength();j++){
            org.w3c.dom.Element array=(org.w3c.dom.Element)arrays.item(j);
            if(!array.getAttribute("name").equals(name))continue;
            NodeList nodes=array.getElementsByTagName("item");
            String[] labels=new String[nodes.getLength()];
            for(int i=0;i<labels.length;i++)labels[i]=nodes.item(i).getTextContent();
            return labels;
        }
        throw new AssertionError(name);
    }
    private static void meter(){
        GameDebugOverlay.FrameMeter meter=new GameDebugOverlay.FrameMeter();
        check(meter.sample(1000)<0,"first sample needs a baseline");
        for(int t=1000;t<1500;t+=20){
            meter.frame(t);
            meter.frame(t);
        }
        check(meter.sample(1500)==50,"two textures updated during one draw");
        check(meter.sample(1500)==50,"duplicate HUD callback");
        for(int t=1500;t<2100;t+=20)meter.frame(t);
        check(meter.sample(2100)==50,"delayed HUD callback must use actual elapsed time");
        check(meter.sample(2600)<30&&meter.sample(3100)==0,"static image must decay to zero");
        for(int i=0;i<15;i++)meter.frame(3100+33*i);
        meter.reset();
        check(meter.sample(10000)<0,"pause or Surface replacement clears history");
        for(int i=0;i<60;i++)meter.frame(10000+8*i);
        check(meter.sample(10500)==120,"high refresh");
        check(meter.sample(100)<0,"time reset");
    }
    public static void main(String[] args)throws Exception{
        meter();
        Path res=Paths.get(args[0]);
        for(String lang:new String[]{"values","values-en","values-ja"}){
            Path file=res.resolve(lang).resolve("systemnnn_debug.xml");
            String[] lines=labels(file,"systemnnn_debug_lines"),states=labels(file,"systemnnn_debug_states");
            int[] s={10,533,51,1280,720,5,32,32,32,2,1024,256,0,0,0,16};
            String script="folder\\game/example.spt";
            String idle=GameDebugOverlay.describe(lines,states,s,null,script,"",0,0,-1);
            check(idle.contains("example.spt @533")&&!idle.contains("folder")&&idle.contains(states[10]),lang);
            check(idle.startsWith(String.format(lines[0],"—"))&&idle.contains("AUTO"),"pending sample");
            check(idle.split("\n").length==3&&!idle.contains("BGM")&&!idle.contains("1024"),"hide idle data");
            int[] stats={2,80,53,15,12,0,4560,3};
            String live=GameDebugOverlay.describe(lines,states,s,stats,script,"bgm09",85,90,29.84);
            String first=live.split("\n")[0];
            check(first.contains("29.8 FPS")&&first.contains("90")&&first.contains("Vulkan"),"rate next to cap");
            String compact=GameDebugOverlay.rateLine(lines,90,29.84);
            check(first.startsWith(compact)&&!compact.contains("\n")&&!compact.contains("Vulkan"),"compact foreground");
            check(GameDebugOverlay.rateLine(lines,0,0).contains("AUTO"),"AUTO on static screen");
            check(live.contains("85%")&&live.contains("BGM bgm09")&&live.split("\n").length==4,"active layout");
            check(!live.contains("4.56 ms")&&!live.contains("CPU→GPU")&&!live.contains("80 "),"no cumulative counters");
            stats[0]=0;
            check(!GameDebugOverlay.describe(lines,states,s,stats,script,"",0,0,0).contains("Vulkan"),"rebound surface");
            stats[0]=1;stats[6]=-1;
            check(idle.equals(GameDebugOverlay.describe(lines,states,s,stats,script,"",0,0,-1)),"invalid renderer");
            stats[6]=60;stats[5]=2;s[14]=1;s[2]=4;
            String warnings=GameDebugOverlay.describe(lines,states,s,stats,"","",0,30,0);
            check(warnings.contains(states[13])&&warnings.contains("0.0 FPS")&&!warnings.contains("@"),"static title");
            check(warnings.contains(String.format(lines[6],1))&&warnings.contains(String.format(lines[7],2)),"errors");
            check(GameDebugOverlay.describe(lines,states,new int[3],stats,script,"",85,0,50).isEmpty(),"short fields");
        }
        System.out.println("PASS live FPS, coalesced textures, idle and resume, compact HUD in three locales");
    }
}
