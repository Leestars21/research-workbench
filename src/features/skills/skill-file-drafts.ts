export type SkillFileDraft = { text: string; sourceText: string };
type DraftStorage = Pick<Storage, "getItem" | "setItem" | "removeItem" | "key" | "length">;
const PREFIX = "rwb-skill-file-draft-v1:";

function validKey(key: string): boolean {
  try {
    const record = JSON.parse(key);
    if (!Array.isArray(record) || record.length !== 2) return false;
    const [identity, path] = record, scope = JSON.parse(identity);
    return Array.isArray(scope) && scope.length === 5 && Boolean(scope[0]) && Boolean(scope[2]) && scope.slice(0, 3).every(value => typeof value === "string") &&
      (typeof scope[3] === "string" || typeof scope[3] === "number") && typeof scope[4] === "string" &&
      typeof path === "string" && Boolean(path) && !path.startsWith("/") && !/^[A-Za-z]:/.test(path) && !path.includes("\\") && !path.split("/").some(part => part === ".." || part === "." || !part);
  } catch { return false; }
}

/** Each versioned file has its own record, so another window cannot overwrite unrelated drafts. */
export class SkillFileDraftStore extends Map<string, SkillFileDraft> {
  storageError = "";
  private storage?: DraftStorage;
  constructor(storage?: DraftStorage) {
    super();
    this.storage = storage;
    if (!storage) { this.storageError = "本机草稿存储不可用，当前修改保留在应用内存中。"; return; }
    try {
      for (let index = 0; index < storage.length; index++) {
        const name = storage.key(index);
        if (!name?.startsWith(PREFIX)) continue;
        try {
          const key = decodeURIComponent(name.slice(PREFIX.length));
          const record = JSON.parse(storage.getItem(name) || "null");
          if (!validKey(key) || record?.version !== 1 || typeof record.text !== "string" || typeof record.sourceText !== "string") throw Error("invalid draft record");
          super.set(key, { text: record.text, sourceText: record.sourceText });
        } catch { this.storageError = "有草稿记录无法读取；原本机记录已保留。"; }
      }
    } catch { this.storageError = "读取本机草稿失败，原记录已保留。"; }
  }
  override set(key: string, value: SkillFileDraft): this {
    super.set(key, value);
    try {
      if (!this.storage || !validKey(key)) throw Error("draft storage unavailable");
      this.storage.setItem(PREFIX + encodeURIComponent(key), JSON.stringify({ version: 1, ...value }));
      this.storageError = "";
    } catch { this.storageError = "保存本机草稿失败，当前修改保留在应用内存中。请复制草稿后再关闭程序。"; }
    return this;
  }
  override delete(key: string): boolean {
    const removed = super.delete(key);
    try {
      if (!this.storage) throw Error("draft storage unavailable");
      this.storage.removeItem(PREFIX + encodeURIComponent(key));
      this.storageError = "";
    } catch { this.storageError = "本机旧草稿未清除，重启后可能再次出现；已保存的 Skill 文件保留。"; }
    return removed;
  }
}

export function localSkillFileDrafts(): SkillFileDraftStore {
  try { return new SkillFileDraftStore(localStorage); }
  catch { return new SkillFileDraftStore(); }
}
