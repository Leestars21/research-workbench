-- A withheld name must not enter the snapshot.
SELECT CASE WHEN ?3=0 THEN '' WHEN ?3=1 AND json_type(p.data,'$.name')='text'
  AND length(CAST(json_extract(p.data,'$.name') AS BLOB)) BETWEEN 1 AND 480
  THEN json_extract(p.data,'$.name') END FROM main.projects AS p
WHERE p.id=?1 COLLATE BINARY AND typeof(p.data)='text'
  AND length(CAST(p.data AS BLOB)) BETWEEN 2 AND 262144
  AND json_valid(p.data) AND json_type(p.data)='object'
  AND instr(p.data,'\u0000')=0 AND instr(p.data,char(0))=0
  AND NOT EXISTS (SELECT 1 FROM json_each(p.data) GROUP BY key HAVING count(*)<>1)
  AND json_type(p.data,'$.id')='text' AND json_extract(p.data,'$.id')=p.id COLLATE BINARY
  AND json_type(p.data,'$.updatedAt')='text' AND json_extract(p.data,'$.updatedAt')=?2
  AND json_type(p.data,'$.paperIds')='array' AND json_array_length(p.data,'$.paperIds')<=10000
  AND NOT EXISTS (SELECT 1 FROM json_each(p.data,'$.paperIds') WHERE type<>'text')
  AND NOT EXISTS (SELECT 1 FROM main.local_trash WHERE kind='project' AND object_id=p.id AND restored_at IS NULL)
LIMIT 2
