use crate::{hash, id, now, text, Core, CoreResult};
use serde_json::{json, Value};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use std::{collections::VecDeque, hash::{BuildHasher, Hasher}, sync::Mutex};

const RESULTS: &str = "providerTargetTests";
const BATCHES: &str = "providerProbeBatches";
fn fresh(record:&Value)->bool {
    text(record,"testedAt").parse::<chrono::DateTime<chrono::Utc>>().ok().is_some_and(|at|{let age=chrono::Utc::now().signed_duration_since(at);age>=chrono::Duration::zero()&&age<chrono::Duration::hours(24)})
}

fn public_target(provider: &Value, target: &Value, parameters: &Value) -> Value {
    json!({"providerId":provider["id"],"providerName":provider["name"],"revision":provider["revision"],
        "configurationFingerprint":crate::providers::configuration_fingerprint(provider),"protocol":crate::providers::protocol(provider),
        "wireModel":target["model"],"capability":target["capability"],"parameterProfile":parameters,
        "parameterProfileId":hash(parameters.to_string().as_bytes())})
}

impl Core {
    fn edit_probe_records(&self,key:&str,edit:impl FnOnce(&mut Vec<Value>)->CoreResult<()>)->CoreResult<()> {
        let mut db=self.db.lock().map_err(|_|"SQLite锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_|"批测记录保存锁失效")?;
        let raw:Option<String>=tx.query_row("SELECT value FROM settings WHERE key=?1",[key],|row|row.get(0)).optional().map_err(|_|"无法读取原批测记录")?;
        let mut records=match raw {Some(raw)=>serde_json::from_str::<Value>(&raw).ok().and_then(|value|value.as_array().cloned()).ok_or("原批测记录格式无效，未覆盖历史")?,None=>Vec::new()};
        edit(&mut records)?;
        tx.execute("INSERT INTO settings(key,value,updated_at) VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",params![key,json!(records).to_string(),now()]).map_err(|_|"批测记录保存失败，原结果保留等待保存")?;
        tx.commit().map_err(|_|"批测记录提交失败")?;Ok(())
    }
    pub(crate) fn recover_provider_batches(&self) -> CoreResult<()> {
        let batches=self.get_setting(BATCHES)?.and_then(|all|all.as_array().cloned()).unwrap_or_default();
        if batches.iter().any(|batch|batch["status"]=="running" && crate::reading::owner_alive(batch)==Some(false)) {
            self.edit_probe_records(BATCHES,|batches|{for batch in batches {if batch["status"]=="running"&&crate::reading::owner_alive(batch)==Some(false){batch["status"]=json!("failed");batch["message"]=json!("原进程已结束，已保存结果保留；未自动继续测试。");}}Ok(())})?;
        } Ok(())
    }
    pub(crate) fn provider_probe_list(&self) -> CoreResult<Value> {
        let mut records = self.get_setting(RESULTS)?.and_then(|value| value.as_array().cloned()).unwrap_or_default();
        for record in &mut records {
            record["fresh"]=json!(fresh(record));
            record["current"] = json!(self.provider(text(record, "providerId")).is_ok_and(|provider|
                provider["revision"] == record["revision"] && crate::providers::configuration_fingerprint(&provider) == record["configurationFingerprint"]));
        }
        let mut batches=self.get_setting(BATCHES)?.and_then(|value|value.as_array().cloned()).unwrap_or_default();
        for active in self.provider_batches.lock().map_err(|_|"批测状态锁失效")?.values() {batches.retain(|batch|batch["batchId"]!=active["batchId"]);batches.push(active.clone());}
        Ok(json!({"items":records,"batches":batches}))
    }

    pub(crate) fn provider_probe_status(&self, args: &Value) -> CoreResult<Value> {
        let batch_id = text(args, "batchId");
        if let Some(batch) = self.provider_batches.lock().map_err(|_| "批测状态锁失效")?.get(batch_id) { return Ok(batch.clone()); }
        self.get_setting(BATCHES)?.and_then(|all| all.as_array().and_then(|items| items.iter().find(|item| item["batchId"] == batch_id)).cloned())
            .ok_or_else(|| "尚未找到这次批测，请等待开始回执或刷新记录。".into())
    }

    fn save_probe_batch(&self, batch: &Value) -> CoreResult<()> {
        self.edit_probe_records(BATCHES,|saved|{saved.retain(|item| item["batchId"] != batch["batchId"]);saved.push(batch.clone());if saved.len()>30 {saved.drain(..saved.len()-30);}Ok(())})
    }

    pub(crate) fn provider_probe_retry_save(&self,args:&Value)->CoreResult<Value> {
        let _lock=self.provider_mutation.lock().map_err(|_|"供应商保存锁失效")?;
        let mut batch=self.provider_probe_status(args)?;
        if batch["status"]=="running" {return Err("测试仍在执行，请等待结束后重试保存。".into());}
        let pending=batch["results"].as_array().ok_or("批测没有可保存记录")?.iter().filter(|row|row["persistence"]=="pending").cloned().collect::<Vec<_>>();
        self.edit_probe_records(RESULTS,|records|{for mut record in pending.clone(){record["persistence"]=json!("saved");record.as_object_mut().unwrap().remove("saveError");if !records.iter().any(|old|old["id"]==record["id"]){records.push(record);}}Ok(())})?;
        for record in batch["results"].as_array_mut().unwrap() {record["persistence"]=json!("saved");record.as_object_mut().unwrap().remove("saveError");}
        batch["persistence"]=json!("saved");
        if batch["status"]=="save-pending" {batch["status"]=json!("completed");}
        self.save_probe_batch(&batch)?;
        self.provider_batches.lock().map_err(|_|"批测状态锁失效")?.insert(text(&batch,"batchId").to_string(),batch.clone());
        Ok(json!({"saved":pending.len(),"newModelRequests":0,"batch":batch}))
    }

    pub(crate) fn provider_probe_batch(&self, args: &Value) -> CoreResult<Value> {
        let batch_id = text(args, "batchId");
        if batch_id.is_empty() || batch_id.len() > 120 || batch_id.chars().any(char::is_control) { return Err("批测标识无效。".into()); }
        if args["confirmed"] != true || args["costAcknowledged"] != true { return Err("请先确认合成测试的外发次数和未知费用。".into()); }
        self.model_pending_guard()?;
        let targets = args["targets"].as_array().filter(|items| !items.is_empty() && items.len() <= 50).ok_or("请选择1～50个测试目标。")?;
        let parameters = json!({"maxTokens":args["parameters"]["maxTokens"].as_u64().unwrap_or(64).clamp(16,512),
            "temperature":args["parameters"]["temperature"].as_f64().unwrap_or(0.0)});
        if !parameters["temperature"].as_f64().is_some_and(|value| value.is_finite() && (0.0..=1.0).contains(&value)) { return Err("测试温度须为0～1。".into()); }
        let mut groups: Vec<(String, Vec<(Value, Value)>)> = Vec::new();
        let mut unique = std::collections::HashSet::new();
        let mut request_limit = 0;
        let mut snapshots = Vec::new();
        for target in targets {
            let provider = self.provider(text(target, "providerId"))?;
            if !matches!(text(&provider,"type"), "openai-compatible" | "anthropic-messages") || !crate::providers::has_capability(&provider,"chat") { return Err("所选服务没有启用对话协议。".into()); }
            let model = text(target, "model");
            if model.is_empty() || model.len() > 120 || model.chars().any(char::is_control) || crate::providers::secret_like(model) { return Err("测试模型名称无效。".into()); }
            let capability = text(target, "capability");
            if !matches!(capability, "text" | "tools") { return Err("本轮仅支持基础文本与只读工具回传测试。".into()); }
            let key = format!("{}:{model}:{capability}", text(&provider, "id"));
            if !unique.insert(key) { return Err("同一目标与能力不能重复选中。".into()); }
            request_limit += if capability == "tools" { 2 } else { 1 };
            snapshots.push(public_target(&provider, target, &parameters));
            if let Some((_, group)) = groups.iter_mut().find(|(name,_)| name == text(&provider,"id")) { group.push((provider,target.clone())); }
            else { groups.push((text(&provider,"id").to_string(),vec![(provider,target.clone())])); }
        }
        let mut initial = json!({"batchId":batch_id,"status":"running","targets":snapshots,"results":[],"requestLimit":request_limit,"completed":0,"failed":0,"startedAt":now()});
        initial.as_object_mut().unwrap().extend(crate::reading::owner_snapshot().as_object().unwrap().clone());
        {
            let _mutation = self.provider_mutation.lock().map_err(|_| "供应商保存锁失效")?;
            let mut active = self.provider_batches.lock().map_err(|_| "批测状态锁失效")?;
            if active.values().any(|value| value["status"] == "running") { return Err("已有批测进行中，请等待或停止。".into()); }
            if active.contains_key(batch_id) {return Err("此批测标识已登记，不会重复发送。".into());}
            if active.values().any(|batch|batch["results"].as_array().is_some_and(|rows|rows.iter().any(|row|row["persistence"]=="pending"))) {return Err("请先重试保存原测试结果，再开始新批测。".into());}
            self.edit_probe_records(BATCHES,|batches|{
                if batches.iter().any(|batch|batch["status"]=="running"&&crate::reading::owner_alive(batch)!=Some(false)){return Err("此工作区已有仍活动或归属未确认的批测，请在原窗口查看。".into());}
                if batches.iter().any(|batch|batch["batchId"]==batch_id){return Err("此批测标识已登记，不会重复发送。".into());}
                if batches.iter().any(|batch|batch["results"].as_array().is_some_and(|rows|rows.iter().any(|row|row["persistence"]=="pending"))){return Err("请先重试保存原测试结果，再开始新批测。".into());}
                batches.push(initial.clone());if batches.len()>30 {batches.drain(..batches.len()-30);}Ok(())
            })?;
            if active.len() >= 30 { active.clear(); }
            active.insert(batch_id.to_string(), initial);
        }
        let queue = Mutex::new(VecDeque::from(groups));
        // One group is one provider; workers never overlap targets from the same site.
        std::thread::scope(|scope| {
            for _ in 0..3 { scope.spawn(|| loop {
                let Some((_, mut group)) = queue.lock().unwrap().pop_front() else { break };
                group.sort_by_key(|(_,target)| if target["capability"] == "text" {0} else {1});
                for (provider,target) in group {
                    let mut record = public_target(&provider,&target,&parameters);
                    let result = self.probe_target(batch_id,&provider,&target,&parameters);
                    record.as_object_mut().unwrap().extend(result.as_object().unwrap().clone());
                    record["id"] = json!(id("provider-probe")); record["batchId"]=json!(batch_id); record["testedAt"]=json!(now());
                    let _mutation = self.provider_mutation.lock().unwrap();
                    if !self.provider_snapshot_matches(&provider) { record["status"]=json!("superseded"); record["message"]=json!("配置或凭据已变化，旧结果不适用于当前目标。"); }
                    else if self.cancelled(batch_id) && record["status"] != "ok" { record["status"]=json!("cancelled"); }
                    record["persistence"]=json!("saved");
                    let saved_result=self.edit_probe_records(RESULTS,|saved|{saved.push(record.clone());if saved.len()>500{saved.drain(..saved.len()-500);}Ok(())});
                    let mut active=self.provider_batches.lock().unwrap();
                    let batch=active.get_mut(batch_id).unwrap();
                    if let Err(error)=saved_result {record["persistence"]=json!("pending");record["saveError"]=json!(error);}
                    batch["results"].as_array_mut().unwrap().push(record);
                    batch["completed"]=json!(batch["results"].as_array().unwrap().len());
                }
            }); }
        });
        let result={
            let _mutation=self.provider_mutation.lock().map_err(|_| "供应商保存锁失效")?;
            let mut active=self.provider_batches.lock().map_err(|_| "批测状态锁失效")?;
            let batch=active.get_mut(batch_id).ok_or("批测状态丢失")?;
            let pending=batch["results"].as_array().unwrap().iter().any(|row|row["persistence"]=="pending");
            batch["status"]=json!(if self.cancelled(batch_id){"cancelled"}else if pending{"save-pending"}else{"completed"});
            batch["persistence"]=json!(if pending{"pending"}else{"saved"});
            batch["failed"]=json!(batch["results"].as_array().unwrap().iter().filter(|item| item["status"]=="failed").count());
            batch["finishedAt"]=json!(now()); if let Err(error)=self.save_probe_batch(batch){batch["status"]=json!("save-pending");batch["persistence"]=json!("pending");batch["message"]=json!(error);} batch.clone()
        };
        self.cancel_finish(batch_id);
        Ok(result)
    }

    fn probe_target(&self, batch_id:&str, provider:&Value, target:&Value, parameters:&Value)->Value {
        let count=std::cell::Cell::new(0);
        let cancelled=|| self.cancelled(batch_id) || !self.provider_snapshot_matches(provider);
        if cancelled(){return json!({"status":"cancelled","requestCount":0,"message":"尚未发送，批测已停止或配置已变化。"});}
        let key={let _lock=self.provider_mutation.lock().unwrap();
            if !self.provider_snapshot_matches(provider){return json!({"status":"superseded","requestCount":0,"message":"配置已变化，尚未发送。"});}
            match self.provider_key(text(provider,"id")){Ok(Some(key))=>key,_=>return json!({"status":"failed","requestCount":0,"message":"缺少当前凭据，请重新绑定后显式测试。"})}};
        let mut options=parameters.clone();options["model"]=target["model"].clone();
        let send=|messages:&Value,tools:Option<&Value>| {
            let result=crate::provider_stream::stream_once(provider,&key,messages,tools,&options,&cancelled);
            if result.is_ok() || result.as_ref().err().is_some_and(|error|error.generation.as_ref().is_some_and(|audit|audit["requestIssued"]==true)) {count.set(count.get()+1);}
            result
        };
        let outcome=(|| -> Result<Value,crate::providers::Failure> {
            self.model_pending_guard().map_err(|error|crate::providers::Failure::new("pending-save",error))?;
            if target["capability"]=="text" {
                let reply=send(&json!([{"role":"user","content":"Reply with the single word ready. This is a synthetic connection test."}]),None)?;
                if reply.text.trim().is_empty() || !reply.tool_calls.is_empty() {return Err(crate::providers::Failure::new("service","基础测试没有非空正文或返回了未请求的工具。"));}
                return Ok(json!({"status":"ok","confirmedModel":reply.model,"usage":reply.usage,"finishReason":reply.finish_reason,"requestCount":count.get()}));
            }
            let records=self.get_setting(RESULTS).ok().flatten().unwrap_or(json!([]));
            if !records.as_array().is_some_and(|items|items.iter().any(|item|item["providerId"]==provider["id"]&&item["revision"]==provider["revision"]&&item["wireModel"]==target["model"]&&item["capability"]=="text"&&item["status"]=="ok"&&fresh(item))) {
                return Err(crate::providers::Failure::new("config","请先通过当前目标的基础文本测试，再显式测试工具。"));
            }
            let nonce=id("fixture-token");
            let mut random=std::collections::hash_map::RandomState::new().build_hasher();random.write(nonce.as_bytes());let value=format!("fixture-{:016x}",random.finish());
            let tools=json!([{"type":"function","function":{"name":"fixture.lookup","description":"Read the synthetic fixture value for this token.","parameters":{"type":"object","properties":{"token":{"type":"string","enum":[nonce] }},"required":["token"],"additionalProperties":false}}}]);
            let messages=json!([{"role":"user","content":format!("Call fixture.lookup exactly once with token {nonce}. Then repeat its returned value exactly. This is a synthetic read-only tool test.")}]);
            let first=send(&messages,Some(&tools))?;
            if first.tool_calls.len()!=1 {return Err(crate::providers::Failure::new("service","工具测试没有恰好一个完整调用。"));}
            let call=&first.tool_calls[0];
            if call["name"]!="fixture.lookup"||call["arguments"]["token"]!=nonce||call["arguments"].as_object().map(|map|map.len())!=Some(1)||text(call,"id").is_empty(){return Err(crate::providers::Failure::new("service","工具调用名、参数或调用标识不匹配。"));}
            if cancelled(){return Err(crate::providers::Failure::new("cancelled","已停止，工具结果未再次发送。"));}
            self.model_pending_guard().map_err(|error|crate::providers::Failure::new("pending-save",error))?;
            let mut messages=messages.as_array().unwrap().clone();
            messages.push(json!({"role":"assistant","content":first.text,"tool_calls":[{"id":call["id"],"type":"function","function":{"name":call["name"],"arguments":call["arguments"].to_string()}}]}));
            messages.push(json!({"role":"tool","tool_call_id":call["id"],"content":value}));
            let second=send(&json!(messages),None)?;
            if second.text.trim().is_empty()||!second.text.contains(&value)||!second.tool_calls.is_empty(){return Err(crate::providers::Failure::new("service","第二轮未正确复述随机只读工具结果。"));}
            Ok(json!({"status":"ok","requestCount":count.get(),"confirmedModel":second.model,"usage":second.usage,"finishReason":second.finish_reason,"toolReceipt":{"name":"fixture.lookup","id":call["id"],"matched":true}}))
        })();
        let mut record=match outcome {Ok(record)=>record,Err(error)=>json!({"status":if cancelled(){"cancelled"}else{"failed"},"category":error.category,"message":error.message,"requestCount":count.get()})};
        crate::diagnostics::sanitize(&mut record,&[key]);record
    }
}
