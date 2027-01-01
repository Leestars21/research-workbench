-- Independent field choices for a single approved edge.
SELECT json_array(CASE WHEN ?10=0 THEN 'withheld'
            WHEN ?10=1 AND p.triage IN ('Inbox','To Read','Reading','Important','Reviewed','Rubbish')
            THEN p.triage END,
       CASE WHEN ?11=0 THEN '' WHEN ?11=1 AND typeof(p.title)='text'
            AND length(CAST(p.title AS BLOB)) BETWEEN 1 AND 480
            AND json_type(p.metadata,'$.title')='text'
            AND json_extract(p.metadata,'$.title')=p.title COLLATE BINARY THEN p.title END)
FROM main.papers AS p
JOIN main.library_records AS r ON r.paper_id=p.id
JOIN main.library_origins AS o ON o.paper_id=p.id
JOIN main.library_sources AS s ON s.source_id=o.source_id
JOIN main.library_origin_versions AS v ON v.source_id=o.source_id
 AND v.source_item_key=o.source_item_key AND v.source_version=o.source_version
JOIN main.projects AS j ON j.id=?1 COLLATE BINARY
WHERE p.id=?2 COLLATE BINARY AND p.zotero_key=''
  AND r.revision=?3 AND typeof(r.revision)='integer'
  AND o.source_id=?4 COLLATE BINARY AND s.library_identity=?5 COLLATE BINARY
  AND s.scope=?6 COLLATE BINARY AND o.source_item_key=?7 COLLATE BINARY
  AND o.source_version=?8 AND o.revision=?9
  AND v.metadata_sha256=o.metadata_sha256 AND v.raw_sha256=o.raw_sha256
  AND typeof(p.metadata)='text' AND length(CAST(p.metadata AS BLOB)) BETWEEN 2 AND 262144
  AND p.metadata=v.metadata COLLATE BINARY AND json_valid(p.metadata) AND json_type(p.metadata)='object'
  AND instr(p.metadata,'\u0000')=0 AND instr(p.metadata,char(0))=0
  AND NOT EXISTS (SELECT 1 FROM json_each(p.metadata) GROUP BY key HAVING count(*)<>1)
  AND json_type(p.metadata,'$.id')='text' AND json_extract(p.metadata,'$.id')=p.id COLLATE BINARY
  AND json_extract(p.metadata,'$.source')='workbench-local-library'
  AND json_extract(p.metadata,'$.key')=''
  AND json_type(p.metadata,'$.zoteroStatus') IS NULL
  AND json_type(p.metadata,'$.deleted') IS NULL
  AND (SELECT count(*) FROM json_each(j.data,'$.paperIds') WHERE type='text' AND value=p.id COLLATE BINARY)=1
  AND NOT EXISTS (SELECT 1 FROM main.local_trash WHERE kind='paper' AND object_id=p.id AND restored_at IS NULL)
  AND NOT EXISTS (SELECT 1 FROM main.local_trash WHERE kind='project' AND object_id=j.id AND restored_at IS NULL)
LIMIT 2
