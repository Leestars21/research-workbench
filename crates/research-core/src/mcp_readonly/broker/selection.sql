-- Internal identity only, for one native paper pick. Never send this row across the broker.
SELECT r.revision,o.source_id,s.library_identity,s.scope,o.source_item_key,o.source_version,o.revision,
       CASE WHEN ?3=1 THEN p.title END, CASE WHEN ?4=1 THEN p.triage END
FROM main.projects j JOIN main.papers p ON p.id=?2 COLLATE BINARY
JOIN main.library_records r ON r.paper_id=p.id
JOIN main.library_origins o ON o.paper_id=p.id
JOIN main.library_sources s ON s.source_id=o.source_id
WHERE j.id=?1 COLLATE BINARY AND length(CAST(j.data AS BLOB)) BETWEEN 2 AND 262144
  AND json_valid(j.data) AND json_extract(j.data,'$.id')=j.id COLLATE BINARY
  AND json_type(j.data,'$.paperIds')='array'
  AND (SELECT count(*) FROM json_each(j.data,'$.paperIds') WHERE type='text' AND value=?2 COLLATE BINARY)=1
  AND (?3=0 OR (?3=1 AND typeof(p.title)='text' AND length(CAST(p.title AS BLOB)) BETWEEN 1 AND 480))
  AND (?4=0 OR (?4=1 AND p.triage IN ('Inbox','To Read','Reading','Important','Reviewed','Rubbish')))
  AND NOT EXISTS(SELECT 1 FROM main.local_trash WHERE restored_at IS NULL AND
      ((kind='project' AND object_id=?1) OR (kind='paper' AND object_id=?2)))
LIMIT 2
