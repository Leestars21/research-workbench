SELECT v.version,b.relative_root,b.bytes
FROM local_capture_versions v
JOIN local_capture_blobs b ON b.sha256=v.pdf_sha256
JOIN local_capture_summary_pending p ON p.attachment_key=v.attachment_key
 AND p.paper_id=v.paper_id AND p.pdf_sha256=v.pdf_sha256
WHERE v.paper_id=?1 AND v.attachment_key=?2 AND v.pdf_sha256=?3
 AND p.state='awaiting_approval' AND p.id='summary-pending-' || v.attachment_key;
