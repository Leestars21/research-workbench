import { useEffect, useState } from "react";
import { Markdown } from "../notes/Markdown";
import "./help.css";
import { helpTopics } from "./help-document";

export { helpTopics } from "./help-document";

export default function HelpCenter({
  initialTopic = "start",
  externalNavigation = false,
  onAction,
  onLink,
  applicationVersion,
}: {
  applicationVersion?: string;
  initialTopic?: string;
  externalNavigation?: boolean;
  onAction: (target: string) => void;
  onLink: (href: string) => void;
}) {
  const [topic, setTopic] = useState(
    initialTopic in helpTopics ? initialTopic : "start",
  );
  const [query, setQuery] = useState("");
  useEffect(() => {
    setTopic(initialTopic in helpTopics ? initialTopic : "start");
  }, [initialTopic]);
  return (
    <div className="section help-center">
      <div className="workspace-heading">
        <div>
          <h2>帮助中心</h2>
          <p>随应用提供，可离线阅读</p>
        </div>
        <button onClick={() => onAction("settings")}>打开设置</button>
      </div>
      {!externalNavigation && (
        <input
          aria-label="搜索帮助"
          placeholder="搜索帮助主题…"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
      )}
      <div
        className={
          "help-layout " + (externalNavigation ? "external-navigation" : "")
        }
      >
        {!externalNavigation && (
          <nav aria-label="帮助主题">
            {Object.entries(helpTopics)
              .filter(([, t]) => (t.title + t.content).includes(query))
              .map(([id, t]) => (
                <button
                  key={id}
                  aria-current={id === topic ? "page" : undefined}
                  onClick={() => setTopic(id)}
                >
                  {t.title}
                </button>
              ))}
          </nav>
        )}
        <article>
          <h3>{helpTopics[topic].title}</h3>
          {topic === "about" && (
            <p aria-label="应用版本">版本 {applicationVersion || "未提供"}</p>
          )}
          <Markdown text={helpTopics[topic].content} onLink={onLink} />
          <div className="toolbar">
            <button onClick={() => onAction("library")}>前往文献库</button>
            <button onClick={() => onAction("skills")}>前往 Skills</button>
            <button onClick={() => onAction("diagnostics")}>打开诊断</button>
          </div>
        </article>
      </div>
    </div>
  );
}
