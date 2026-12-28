import type { Row } from "../../shared/api";

/** Show the stored relation snapshot without claiming either package is its latest version. */
export default function SkillAdapterRelation({ relation }: { relation?: Row | null }) {
  if (!relation?.skillId) return null;
  return <section aria-label="已登记适配关系">
    <h4>已登记适配关系</h4>
    <dl className="settings-facts">
      <div><dt>原包</dt><dd>{relation.upstreamSkillId || "未记录"} · v{relation.upstreamRevision ?? "未知"}</dd></div>
      <div><dt>适配 Skill</dt><dd>{relation.skillId} · v{relation.revision ?? "未知"}</dd></div>
      {relation.note && <div><dt>适配说明</dt><dd>{relation.note}</dd></div>}
    </dl>
    <details><summary>登记版本校验信息</summary><dl className="settings-facts">
      <div><dt>原包树校验值</dt><dd><code>{relation.upstreamTreeHash || "未记录"}</code></dd></div>
      <div><dt>适配树校验值</dt><dd><code>{relation.treeHash || "未记录"}</code></dd></div>
      <div><dt>登记时间</dt><dd>{relation.savedAt || "未记录"}</dd></div>
    </dl></details>
  </section>;
}
