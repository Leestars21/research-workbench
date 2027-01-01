export type GroupMapping = { sourceId: string; byKey: Map<string, string> };
export type SourceGroup = {key: string; name: string; parentKey: string | null};
export type FileMetadata = Record<string, unknown> & {
  title: string; itemType: string; tags: string[]; collections: string[]; doi: string;
};
export type MigrationPreview = {
  sourceId: string; scope: string; planHash: string; blocked: boolean;
  collections: SourceGroup[];
  attachments: Array<{sourceItemKey: string | null; sourceAttachmentKey: string;
    sourceVersion: number | null; isPdf: boolean; state: 'awaiting-user-selection'} |
    {sourceItemKey:string; field:string; state:'awaiting-user-selection'}>;
  losses: Array<{sourceItemKey: string; code: string; fields?: string[]}>;
  rows: Array<{sourceItemKey: string; sourceVersion: number; title: string; metadata: FileMetadata;
    blocked: boolean; sameDoiCandidate: boolean; state: string; paperId: string | null;
    previousVersion: number | null; previousRevision: number | null}>;
};
export function chooseZoteroFile(): Promise<File | null>;
export function prepareZoteroImport(file: File, options: {
  workspaceId: string; localId?: string; allowUnversioned?: boolean;
  callInWorkspace: (id: string, op: string, args: Record<string, unknown>) => Promise<unknown>;
}): Promise<{
  preview: MigrationPreview;
  commit: (confirmedHash: string) => Promise<Array<{paperId: string; sourceItemKey: string; state: string; revision: number; rawSha256: string}>>;
}>;
type SelectedGroup = SourceGroup & {sourceId: string};
export function selectedGroups(preview: MigrationPreview, mapping: GroupMapping, selectedKeys: string[]): SelectedGroup[];
export function groupCreation(group: SelectedGroup, mapping: GroupMapping): {
  op: 'localLibrary.groups.create'; args: {name: string; parentId: string | null};
};
export function organizationChanges(detail: {
  metadata: FileMetadata & {id: string}; origin: {sourceId: string}; revision: number;
  userTags: Array<{name: string}>; groupIds: string[];
}, mapping: GroupMapping): {
  unresolved: string[];
  calls: Array<{op: 'localLibrary.tags.set' | 'localLibrary.memberships.set';
    args: {paperId: string; expectedRevision: number; tags?: string[]; groupIds?: string[]}}>;
};
