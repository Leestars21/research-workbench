import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import {pathToFileURL} from 'node:url';
import {createHash} from 'node:crypto';
import {createModelRunner} from '../src/app/model-runner.ts';
import {createModelRunStore} from '../src/app/model-run-store.ts';

// Only the transport is simulated. The production runner and queue build the packet.
export function nativePendingRunnerFixture({run, target, response, project}) {
  const storageValues=new Map(),finishPackets=[],handoffPackets=[];
  let nativeRequests=0,saveAllowed=false,handoffAllowed=false,nativePending=[];
  const canonical=value=>Array.isArray(value)?'['+value.map(canonical).join(',')+']':value&&typeof value==='object'
    ?'{'+Object.keys(value).sort().map(key=>JSON.stringify(key)+':'+canonical(value[key])).join(',')+'}':JSON.stringify(value);
  const storage={getItem:key=>storageValues.get(key)??null,setItem:(key,value)=>storageValues.set(key,value),
    removeItem:key=>storageValues.delete(key),keys:()=>[...storageValues.keys()]};
  const call=async(op,args)=>{
    if(op==='projects.get'){assert.equal(project?.id,args.id);return{project:structuredClone(project)};}
    if(op==='model.runs.pending.list')return{items:structuredClone(nativePending)};
    if(op==='model.runs.begin')return{run:structuredClone(run),reused:false,inferenceAllowed:true};
    if(op==='native.agent.send'){nativeRequests++;return structuredClone(response);}
    if(op==='model.runs.finish'){
      finishPackets.push(structuredClone(args));
      if(!saveAllowed)throw Error('synthetic SQLite save failure');
      nativePending=[];
      return{run:{...structuredClone(run),state:args.state,revision:2,result:structuredClone(args.result)}};
    }
    if(op==='model.runs.finish.handoff'){
      handoffPackets.push(structuredClone(args.pending.packet));
      if(!handoffAllowed)throw Error('synthetic handoff transport unavailable');
      nativePending=[structuredClone(args.pending)];
      const canonicalPacket=canonical(args.pending.packet);
      return{id:args.id,workspaceId:args.workspaceId,expectedRevision:args.expectedRevision,
        inferenceFinished:true,active:false,durable:true,canonicalPacket,
        pendingFingerprint:createHash('sha256').update(canonicalPacket).digest('hex')};
    }
    throw Error('Unexpected fixture operation: '+op);
  };
  const store=createModelRunStore({call,workspace:()=>({id:run.workspaceId}),storage});
  const runner=createModelRunner({call,store,agent:{option:async()=>({ready:false,route:{kind:'agent'}}),
    run:async()=>{throw Error('External agent must not run');},cancel:async()=>{}}});
  return{runner,store,finishPackets,handoffPackets,get nativeRequests(){return nativeRequests;},
    allowSave:()=>{saveAllowed=true;},
    acknowledgeHandoff:()=>{handoffAllowed=true;},
    async pendingPacket(){
      const result=await runner.run({route:target,purpose:run.purpose||'Synthetic native recovery',
        prompt:run.request?.prompt||'Synthetic source question',origin:run.origin,
        requestId:run.id,costConfirmed:true});
      assert.equal(result.persistence.status,'pending');
      if(handoffAllowed)assert.equal(result.persistence.error,'synthetic SQLite save failure');
      const pending=await store.list();
      assert.equal(pending.length,1);
      assert.equal(pending[0].packet.result.status,response.status);
      assert.equal(nativeRequests,1);
      return pending[0].packet;
    }};
}

if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [inputFile,outputFile]=process.argv.slice(2);
  assert.ok(inputFile&&outputFile,'Input and output fixture paths are required');
  const fixture=nativePendingRunnerFixture(JSON.parse(await fs.readFile(inputFile,'utf8')));
  const packet=await fixture.pendingPacket();
  await fs.writeFile(outputFile,JSON.stringify({packet,nativeRequests:fixture.nativeRequests},null,2),'utf8');
}
