SELECT json_extract(data,'$.updatedAt'), CASE WHEN ?2=1 THEN json_extract(data,'$.name') END
FROM main.projects WHERE id=?1 COLLATE BINARY AND length(CAST(data AS BLOB)) BETWEEN 2 AND 262144
  AND json_valid(data) AND json_extract(data,'$.id')=id COLLATE BINARY
  AND (?2=0 OR (?2=1 AND json_type(data,'$.name')='text'
       AND length(CAST(json_extract(data,'$.name') AS BLOB)) BETWEEN 1 AND 480))
  AND NOT EXISTS(SELECT 1 FROM main.local_trash WHERE kind='project' AND object_id=?1 AND restored_at IS NULL)
LIMIT 2
