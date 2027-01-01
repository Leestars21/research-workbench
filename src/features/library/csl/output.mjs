// citeproc-lua interprets some literal title text as inline markup. Protect the
// delimiters before processing, restore only inside a text token afterwards.
export function protect(value) {
  return JSON.parse(JSON.stringify(value, (_, item) => {
    if (typeof item !== 'string') return item;
    if (/[\uE000\uE001]/u.test(item)) throw Error('CSL_RESERVED_TEXT');
    return item.replaceAll('<','\uE000').replaceAll('>','\uE001');
  }));
}
const tags = new Map([['i','i'],['em','i'],['b','b'],['sup','super'],['sub','sub']]);
const containers = new Set(['csl-entry','csl-left-margin','csl-right-inline','csl-block','csl-indent']);
function escapeHtml(value) {
  return value.replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;');
}
function escapeRtf(value) {
  // RTF \u takes signed UTF-16 units, including both halves of a surrogate pair.
  return value.replace(/[{}\\]|[^\x20-\x7e]/g, ch => {
    const unit = ch.charCodeAt(0);
    if (ch === '\n') return '\\line ';
    if (ch === '\t') return '\\tab ';
    if (unit < 128) return '\\'+ch;
    return '\\u'+(unit>32767 ? unit-65536 : unit)+'?';
  });
}

// Parse only the exact HTML vocabulary of the pinned writer. No DOM parsing,
// active attributes, source HTML passthrough or general-purpose HTML sanitizer.
function entry(row) {
  if (typeof row.html !== 'string' || !row.html.trim()) throw Error('CSL_EMPTY_ENTRY');
  const stack = [];
  let text='', html='', rtf='';
  for (const part of row.html.trim().split(/(<[^<>]*>)/)) {
    if (!part || (/^\s+$/.test(part) && part.includes('\n'))) continue;
    const div = /^<div class="([a-z-]+)">$/.exec(part);
    if (div && containers.has(div[1])) {
      stack.push('div');
      if (div[1] === 'csl-right-inline') { text+=' '; html+=' '; rtf+=' '; }
      continue;
    }
    const tag = /^<(\/?)([a-z]+)>$/.exec(part);
    if (tag) {
      const [,end,name] = tag;
      if (end && stack.pop()!==name) throw Error('CSL_BAD_MARKUP');
      if (end && name==='div') continue;
      if (!tags.has(name)) throw Error('CSL_BAD_MARKUP');
      if (!end) stack.push(name);
      html += '<'+end+name+'>';
      rtf += end ? '}' : '{\\'+tags.get(name)+' ';
      continue;
    }
    if (/[<>]/.test(part)) throw Error('CSL_BAD_MARKUP');
    const literal = part.replaceAll('&#60;','<').replaceAll('&#62;','>').replaceAll('&#38;','&')
      .replaceAll('\uE000','<').replaceAll('\uE001','>').replace(/\r\n?/g,'\n');
    text += literal;
    html += escapeHtml(literal);
    rtf += escapeRtf(literal);
  }
  if (stack.length || !text.trim()) throw Error('CSL_BAD_MARKUP');
  return Object.freeze({id:row.id,text,html,rtf});
}
export function formatRows(rows) { return Object.freeze(rows.map(entry)); }
export function serialize(rows, format) {
  switch (format) {
    case 'txt': return rows.map(row => row.text).join('\n')+'\n';
    case 'html': return '<!doctype html>\n<meta charset="utf-8">\n<title>References</title>\n'+
      rows.map(row => '<p>'+row.html+'</p>').join('\n')+'\n';
    case 'rtf': return '{\\rtf1\\ansi\\uc1\n'+rows.map(row => row.rtf).join('\\par\n')+'}\n';
    default: throw Error('CSL_INVALID_FORMAT');
  }
}
