import type { Row } from "../../shared/api";

const terms = (value: unknown): string[] => Array.isArray(value) ? value.map(item => typeof item === "string" ? item : item?.name || item?.label || "待核对") : typeof value === "string" ? [value] : [];
export default function SkillPackageRequirements({ dependencies, permissions }: { dependencies?: Row | unknown[]; permissions?: Row | unknown[] }) {
  const dependency = Array.isArray(dependencies) ? undefined : dependencies;
  const permission = Array.isArray(permissions) ? undefined : permissions;
  const manifests: Row[] = dependency?.manifests || [];
  const declared = terms(permission?.declaredTools), scripts = terms(permission?.scriptFiles);
  return <section className="skill-package-requirements" aria-label="依赖与权限">
    <h4>依赖与权限</h4>
    <dl className="settings-facts"><div><dt>依赖声明</dt><dd>{manifests.length ? manifests.map(item => item.path).join("、") : terms(dependencies).join("、") || "尚未识别依赖声明"}</dd></div>
      <div><dt>依赖安装</dt><dd>{dependency?.installed === true ? "已安装" : "未安装"}</dd></div>
      <div><dt>声明工具</dt><dd>{declared.join("、") || terms(permissions).join("、") || "未声明"}</dd></div>
      <div><dt>脚本</dt><dd>{scripts.join("、") || "未识别脚本文件"}</dd></div>
      <div><dt>脚本执行</dt><dd>{permission?.scriptsExecuted === true ? "有执行记录" : "未执行"}</dd></div></dl>
    {manifests.map(item => <details key={item.path}><summary>{item.path}</summary>{typeof item.content === "string" ? <pre className="skill-file-text">{item.content}</pre> : <p>此依赖声明未取得可读正文。</p>}</details>)}
  </section>;
}
