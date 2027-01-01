-- name: paper_exists
SELECT EXISTS(SELECT 1 FROM library_records WHERE paper_id=:paper_id);
-- name: preview_put
INSERT INTO local_capture_previews(token,kind,data,expires_at) VALUES(:token,:kind,:data,:expires_at);
-- name: preview_get
SELECT kind,data,expires_at FROM local_capture_previews WHERE token=:token;
-- name: preview_delete
DELETE FROM local_capture_previews WHERE token=:token;
-- name: blob_get
SELECT relative_root,bytes,manifest FROM local_capture_blobs WHERE sha256=:sha256;
-- name: blob_put
INSERT INTO local_capture_blobs(sha256,relative_root,bytes,manifest) VALUES(:sha256,:relative_root,:bytes,:manifest);
-- name: version_get
SELECT attachment_key,version FROM local_capture_versions WHERE paper_id=:paper_id AND pdf_sha256=:sha256;
-- name: version_next
SELECT COALESCE(MAX(version),0)+1 FROM local_capture_versions WHERE paper_id=:paper_id;
-- name: version_put
INSERT INTO local_capture_versions(attachment_key,paper_id,pdf_sha256,version,created_at) VALUES(:attachment_key,:paper_id,:sha256,:version,:now);
-- name: attachment_put
INSERT INTO attachments(key,paper_id,data,cached_at) VALUES(:attachment_key,:paper_id,:data,:now);
-- name: state_put
INSERT INTO attachment_state(paper_id,attachment_key,data,updated_at) VALUES(:paper_id,:attachment_key,:data,:now);
-- name: pending_put
INSERT INTO local_capture_summary_pending(id,paper_id,attachment_key,pdf_sha256,state,data,created_at) VALUES(:id,:paper_id,:attachment_key,:sha256,'awaiting_text',:data,:now) ON CONFLICT(paper_id,pdf_sha256) DO NOTHING;
-- name: pending_list
SELECT p.id,p.paper_id,p.attachment_key,p.pdf_sha256,p.state,p.data,v.version
FROM local_capture_summary_pending p JOIN local_capture_versions v
 ON v.attachment_key=p.attachment_key AND v.paper_id=p.paper_id AND v.pdf_sha256=p.pdf_sha256
WHERE (?1='' OR p.paper_id=?1) ORDER BY p.created_at DESC,p.id LIMIT 100;
-- name: pending_update
UPDATE local_capture_summary_pending SET state=:state WHERE id=:id AND paper_id=:paper_id AND pdf_sha256=:sha256;
