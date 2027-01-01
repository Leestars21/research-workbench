SELECT o.raw_json, o.raw_sha256, o.source_item_key
FROM library_origins AS o JOIN library_sources AS s ON s.source_id = o.source_id
WHERE o.paper_id = ?1 AND o.source_id = ?2 AND s.library_identity = ?3
  AND s.scope = 'web-capture' AND o.source_version = 1;
