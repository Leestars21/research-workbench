-- Return only an exact, explicitly previewed, bounded label. Unknown or unsafe means no row.
WITH RECURSIVE scan(pos, run) AS (
  VALUES(0,0)
  UNION ALL
  SELECT pos+1, CASE WHEN substr(?1,pos+1,1) GLOB '[A-Za-z0-9_-]' THEN run+1 ELSE 0 END
  FROM scan WHERE pos<length(?1) AND pos<120
)
SELECT ?1 WHERE ?3=1 AND typeof(?1)='text' AND ?1=?2 COLLATE BINARY
  AND length(CAST(?1 AS BLOB))<=480 AND length(?1) BETWEEN 1 AND 120
  AND instr(?1,char(0))=0 AND ?1=trim(?1)
  AND ?1 NOT GLOB '*[^a-zA-Z0-9一-龥Α-ω ,，。()（）【】《》.&？！!?＋+–—：:、-]*'
  AND ?1 NOT GLOB '*[A-Za-z]:*' AND instr(?1,'..')=0
  AND instr(?1,'://')=0 AND instr(lower(?1),'www.')=0
  AND instr(lower(?1),'password')=0 AND instr(lower(?1),'secret')=0
  AND instr(lower(?1),'bearer')=0 AND instr(lower(?1),'token')=0
  AND instr(lower(?1),'api key')=0 AND instr(lower(?1),'apikey')=0
  AND instr(lower(?1),'sk-')=0 AND instr(lower(?1),'private key')=0
  AND instr(?1,'密码')=0 AND instr(?1,'密钥')=0 AND instr(?1,'令牌')=0
  AND (SELECT max(run) FROM scan)<24
