import { useEffect, useState } from "react";
import {
  accentPresets,
  appearanceModes,
  defaultAppearanceConfig,
  normalizeHex,
  parseAppearance,
  parseAppearanceConfig,
  type AppearanceConfig,
  type AppearanceId,
} from "../../shared/appearance";

type Props = {
  mode: string;
  config: unknown;
  onMode: (value: AppearanceId) => void;
  onChange: (value: AppearanceConfig) => void;
  disabled?: boolean;
};

/** Uses live application tokens; persistence and reversible preview belong to SettingsCenter. */
export default function AppearanceSettingsPanel({
  mode,
  config,
  onMode,
  onChange,
  disabled = false,
}: Props) {
  const value = parseAppearanceConfig(config);
  const [colorText, setColorText] = useState(value.accentColor ?? "");
  useEffect(() => setColorText(value.accentColor ?? ""), [value.accentColor]);
  const colorProblem =
    colorText.trim() && !normalizeHex(colorText)
      ? "输入 3 位或 6 位 HEX 颜色，例如 #3d5f96。"
      : "";
  const change = (patch: Partial<AppearanceConfig>) =>
    onChange({ ...value, ...patch });

  return (
    <div className="appearance-settings-panel">
      <fieldset disabled={disabled} className="appearance-mode-fieldset">
        <legend>主题模式</legend>
        <div
          className="appearance-mode-options"
          role="radiogroup"
          aria-label="主题模式"
        >
          {appearanceModes.map((option) => (
            <label
              key={option.id}
              className="appearance-mode-option"
              data-selected={parseAppearance(mode) === option.id}
              title={option.summary}
            >
              <input
                type="radio"
                name="appearance-mode"
                value={option.id}
                checked={parseAppearance(mode) === option.id}
                onChange={() => onMode(option.id)}
              />
              <span>{option.name}</span>
            </label>
          ))}
        </div>
      </fieldset>
      <fieldset disabled={disabled} className="appearance-color-fieldset">
        <legend>主题色</legend>
        <div className="appearance-color-options">
          <button
            type="button"
            aria-pressed={value.accentColor === null}
            onClick={() => {
              setColorText("");
              change({ accentColor: null });
            }}
          >
            方案默认
          </button>
          {accentPresets.map((preset) => (
            <button
              type="button"
              key={preset.color}
              className="appearance-color-swatch"
              aria-label={`${preset.name}色 ${preset.color}`}
              aria-pressed={value.accentColor === preset.color}
              onClick={() => {
                setColorText(preset.color);
                change({ accentColor: preset.color });
              }}
            >
              <span aria-hidden="true" style={{ background: preset.color }} />
              {preset.name}
            </button>
          ))}
        </div>
        <div className="appearance-color-inputs">
          <label>
            颜色选择器
            <input
              type="color"
              aria-label="自定义主题色"
              value={value.accentColor ?? "#3d5f96"}
              onChange={(event) => {
                setColorText(event.target.value);
                change({ accentColor: event.target.value });
              }}
            />
          </label>
          <label>
            HEX
            <input
              aria-label="主题色 HEX"
              placeholder="#3d5f96"
              value={colorText}
              aria-invalid={Boolean(colorProblem)}
              maxLength={7}
              onChange={(event) => {
                setColorText(event.target.value);
                const color = normalizeHex(event.target.value);
                if (
                  (color &&
                    event.target.value.replace(/^#/, "").length === 6) ||
                  !event.target.value.trim()
                )
                  change({ accentColor: color });
              }}
              onBlur={() => {
                const color = normalizeHex(colorText);
                if (color) {
                  setColorText(color);
                  change({ accentColor: color });
                }
              }}
            />
          </label>
        </div>
        {colorProblem && (
          <p className="appearance-color-error" role="alert">
            {colorProblem}
          </p>
        )}
        <p className="muted">
          主题色用于按钮、焦点和选中反馈。科研图表、成功、警告与错误颜色保持独立。
        </p>
      </fieldset>
      <fieldset disabled={disabled} className="appearance-layout-fieldset">
        <legend>密度与显示</legend>
        <div className="appearance-form-grid">
          <label>
            布局密度
            <select
              aria-label="布局密度"
              value={value.density}
              onChange={(event) =>
                change({
                  density: event.target.value as AppearanceConfig["density"],
                })
              }
            >
              <option value="compact">紧凑</option>
              <option value="comfortable">舒适</option>
              <option value="spacious">宽松</option>
            </select>
          </label>
          <label>
            界面缩放 <output>{Math.round(value.scale * 100)}%</output>
            <input
              type="range"
              aria-label="界面缩放"
              min="85"
              max="125"
              step="5"
              value={value.scale * 100}
              onChange={(event) =>
                change({ scale: Number(event.target.value) / 100 })
              }
            />
          </label>
        </div>
        <div className="appearance-effects">
          <label>
            <input
              type="checkbox"
              checked={value.motion}
              onChange={(event) => change({ motion: event.target.checked })}
            />
            界面过渡动画
          </label>
          <label>
            <input
              type="checkbox"
              checked={value.reducedMotion}
              onChange={(event) =>
                change({ reducedMotion: event.target.checked })
              }
            />
            减少动态效果
          </label>
          <label>
            <input
              type="checkbox"
              checked={value.translucency}
              onChange={(event) =>
                change({ translucency: event.target.checked })
              }
            />
            轻量透明侧栏
          </label>
        </div>
        <p className="muted">
          缩放调整界面文字与控件，不改变 PDF
          缩放。透明效果默认关闭；动画可随时关闭。
        </p>
      </fieldset>
      <section
        className="appearance-live-preview"
        aria-label="真实组件主题预览"
      >
        <div className="appearance-preview-heading">
          <strong>实时预览</strong>
          <small>当前设置也即时应用到本窗口。</small>
        </div>
        <div className="appearance-preview-workspace">
          <nav className="appearance-preview-navigation" aria-label="预览导航">
            <span aria-current="page">文献库</span>
            <span>科研项目</span>
            <span>笔记</span>
          </nav>
          <div className="appearance-preview-content">
            <table aria-label="文献表格预览">
              <thead>
                <tr>
                  <th>文献</th>
                  <th>状态</th>
                </tr>
              </thead>
              <tbody>
                <tr aria-selected="true">
                  <td title="Comparative study of research methods">
                    Comparative study of research…
                  </td>
                  <td>已选中</td>
                </tr>
                <tr>
                  <td>阅读笔记与证据</td>
                  <td>待核对</td>
                </tr>
              </tbody>
            </table>
            <div className="appearance-preview-toolbar">
              <button
                type="button"
                className="btn-primary"
                disabled={disabled}
                onClick={() =>
                  change({
                    density:
                      value.density === "compact" ? "comfortable" : "compact",
                  })
                }
              >
                预览密度
              </button>
              <button
                type="button"
                disabled={disabled}
                onClick={() => {
                  setColorText("");
                  change({ accentColor: null });
                }}
              >
                默认配色
              </button>
            </div>
            <div className="appearance-preview-agent agent-panel">
              <div className="message user">
                <div className="message-body">请解释这篇论文的失效判据。</div>
              </div>
              <div className="message assistant">
                <div className="message-body">
                  先核对载荷条件，再结合原文公式与来源证据分析。
                </div>
                <details>
                  <summary>来源证据 · 论文第 3 页</summary>
                  <p>预览示例，用于查看来源与展开状态的样式。</p>
                </details>
              </div>
            </div>
            <div
              className="appearance-preview-command"
              role="listbox"
              aria-label="命令菜单预览"
            >
              <div role="option" aria-selected="true">
                <code>/explain</code>
                <span>解释选区、公式或概念</span>
              </div>
              <div role="option" aria-selected="false">
                <code>/context</code>
                <span>查看当前资料范围</span>
              </div>
            </div>
            <label className="appearance-preview-input">
              输入框预览
              <input
                disabled={disabled}
                placeholder="输入 / 查看命令，或写下研究问题"
              />
            </label>
            <div className="appearance-preview-status">
              <span className="appearance-status-success">资料已就绪</span>
              <span className="appearance-status-warning">页码待核验</span>
              <span className="appearance-status-danger">示例错误提示</span>
            </div>
          </div>
        </div>
      </section>
      <button
        type="button"
        className="btn-ghost"
        disabled={disabled}
        onClick={() => {
          setColorText("");
          onMode("light");
          onChange({ ...defaultAppearanceConfig });
        }}
      >
        恢复默认外观
      </button>
    </div>
  );
}
