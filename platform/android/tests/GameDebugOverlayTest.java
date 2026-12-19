package com.tyranor.runtime.systemnnn;

import java.nio.file.Path;
import java.nio.file.Paths;
import javax.xml.parsers.DocumentBuilderFactory;
import org.w3c.dom.NodeList;

public final class GameDebugOverlayTest {
    private static void check(boolean pass,String reason){
        if(!pass)throw new AssertionError(reason);
    }
    private static String[] labels(Path file)throws Exception{
        NodeList nodes=DocumentBuilderFactory.newInstance().newDocumentBuilder()
            .parse(file.toFile()).getElementsByTagName("item");
        String[] labels=new String[nodes.getLength()];
        for(int i=0;i<labels.length;i++)labels[i]=nodes.item(i).getTextContent();
        return labels;
    }
    public static void main(String[] args)throws Exception{
        Path res=Paths.get(args[0]);
        for(String lang:new String[]{"values","values-en","values-ja"}){
            String[] lines=labels(res.resolve(lang).resolve("systemnnn_debug.xml"));
            int[] state={10,533,51,1280,720,5,32,32,32,2,1024,256,1,0,0,16};
            String file="folder\\game/example.spt";
            String old=GameDebugOverlay.describe(lines,state,null,file,"",128,85,0);
            check(old.contains("example.spt")&&!old.contains("folder")&&old.contains("NATIVE_PANEL"),lang);
            check(!old.contains("GPU")&&old.contains("85%")&&old.contains("AUTO"),"legacy renderer");
            int[] stats={2,80,53,15,12,0,4560,3};
            String live=GameDebugOverlay.describe(lines,state,stats,file,"",128,85,90);
            check(live.contains("Vulkan")&&live.contains("4.56 ms")&&live.contains("CPU→GPU 15")&&live.contains("90 FPS"),"current GPU");
            stats[0]=0;
            String pending=GameDebugOverlay.describe(lines,state,stats,file,"",128,85,0);
            check(!pending.contains("Vulkan")&&pending.contains("GPU 53"),"rebound surface");
            stats[0]=1;stats[6]=-1;
            check(old.equals(GameDebugOverlay.describe(lines,state,stats,file,"",128,85,0)),"invalid sample");
            check(GameDebugOverlay.describe(lines,new int[3],stats,file,"",128,85,0).isEmpty(),"short fields");
        }
        System.out.println("PASS debug display, three locales and legacy snapshots");
    }
}
