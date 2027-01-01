import assert from "node:assert/strict";
import { test } from "node:test";
import { readingQuestionIndex, resolvedFailures } from "../src/features/agents/reading-navigation.ts";
import { restoreAnswerReturn } from "../src/features/agents/answer-return.ts";
const q={id:"q",role:"user",text:"same"}, q2={...q,id:"q2"};
const failed={role:"assistant",id:"a",parentMessageId:"q",text:"",status:"failed",contextRecord:{modelRunId:"r1"}};
const ok={...failed,id:"b",text:"answer",status:"completed",contextRecord:{modelRunId:"r2"}};
function check(rows,links=[]) {
  return [...resolvedFailures(rows,new Map(links),rows.map(m=>readingQuestionIndex(rows,m)),t=>t==="tool")];
}
test("only a later, nonempty answer to the same unambiguous question resolves a failure",()=>{
 assert.deepEqual(check([q,failed,ok]),[failed]);
 for(const rows of [[q,ok,failed],[q,failed,{...ok,text:" "}],[q,q,failed,ok],[q,failed,{...ok,status:"partial"}],[q,{...failed,text:"partial"},ok],[q,failed,{...ok,text:"tool",contextRecord:{progressivePaper:true}}]])assert.deepEqual(check(rows),[]);
});
test("same text with a new question needs an explicit run link",()=>{
 const rows=[q,failed,q2,{...ok,parentMessageId:"q2"}];
 assert.deepEqual(check(rows),[]);
 assert.deepEqual(check(rows,[["r2","r1"]]),[failed]);
 assert.deepEqual(check(rows,[["r2","middle"],["middle","r1"]]),[failed]);
 assert.deepEqual(check(rows,[["r2","other"]]),[]);
});
test("failed execution or a partial tool result cannot resolve an earlier failure",()=>{
 for (const status of ["failed", "partial", "interrupted", "cancelled", "generating", "running"])
   assert.deepEqual(check([q,failed,{...ok,streamActivity:{execution:{status}}}]),[]);
 assert.deepEqual(check([q,failed,{...ok,streamActivity:{status:"failed",error:"tool execution failed"}}]),[]);
 assert.deepEqual(check([q,failed,{...ok,error:"request failed"}]),[]);
});
test("return to exact answer, reject stale attempt, owner or run",()=>{
 const message={dataset:{messageId:"a",attemptId:"1",modelRunId:"r1"}};
 const viewport={querySelectorAll:()=>[message],scrollTop:0};
 const snapshot={owner:"session",messageId:"a",attemptId:"1",runId:"r1",scrollTop:80};
 for(const changes of [{attemptId:"2"},{owner:"other"},{runId:"r2"}])assert.equal(restoreAnswerReturn(viewport,{...snapshot,...changes},"session"),false);
 assert.equal(restoreAnswerReturn(viewport,snapshot,"session"),true);
 assert.equal(viewport.scrollTop,80);
});
