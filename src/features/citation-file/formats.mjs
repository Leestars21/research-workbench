// Only parse text. Never expand BibTeX commands, resolve crossrefs or open attachments.
export function requireValue(value, code) {
  if (!value) throw new Error(code);
}
const limit = items => requireValue(items.length <= 100, 'TOO_MANY_RECORDS');

export function parseRis(text) {
  const records = [];
  let fields;
  for (const line of text.split('\n')) {
    if (!line.trim()) continue;
    const match = /^([A-Za-z][A-Za-z0-9]) +-[ \t]?(.*)$/.exec(line);
    if (!match) {
      requireValue(fields?.length && /^\s/.test(line), 'RIS_INVALID_LINE');
      fields.at(-1)[1] += '\n' + line.trimStart();
      continue;
    }
    const name = match[1].toUpperCase(), value = match[2];
    if (name === 'TY') {
      requireValue(!fields && value.trim(), 'RIS_UNEXPECTED_TY');
      fields = [];
    }
    requireValue(fields, 'RIS_MISSING_TY');
    if (name === 'ER') {
      requireValue(!value.trim(), 'RIS_INVALID_ER');
      records.push({kind:fields[0][1].trim().toUpperCase(), fields});
      limit(records);
      fields = undefined;
    } else {
      requireValue(fields.length < 2048, 'TOO_MANY_FIELDS');
      fields.push([name,value]);
    }
  }
  requireValue(!fields, 'RIS_MISSING_ER');
  return records;
}

// Parse balanced values, including escaped delimiters, nested groups and quoted fields.
export function parseBibtex(text) {
  const records = [];
  let i = 0;
  function skip() {
    while (i < text.length) {
      if (/\s/.test(text[i])) i++;
      else if (text[i] === '%') {
        const end = text.indexOf('\n',i);
        i = end < 0 ? text.length : end + 1;
      } else break;
    }
  }
  function word() {
    const start = i;
    while (i < text.length && /[A-Za-z0-9_:-]/.test(text[i])) i++;
    requireValue(i > start, 'BIB_EXPECTED_NAME');
    return text.slice(start,i).toLowerCase();
  }
  function value() {
    const open = text[i];
    if (open !== '{' && open !== '"') {
      const start = i;
      while (i < text.length && /[0-9]/.test(text[i])) i++;
      requireValue(i > start, 'BIB_MACRO_OR_INVALID_VALUE');
      return text.slice(start,i);
    }
    const start = ++i;
    let depth = 0;
    while (i < text.length) {
      const ch = text[i++];
      if (ch === '\\') { i++; continue; }
      if (!depth && ch === (open === '{' ? '}' : '"')) return text.slice(start,i-1);
      if (ch === '{') requireValue(++depth <= 40, 'BIB_NESTING_LIMIT');
      if (ch === '}') requireValue(--depth >= 0, 'BIB_UNBALANCED_VALUE');
    }
    throw new Error('BIB_UNCLOSED_VALUE');
  }
  skip();
  while (i < text.length) {
    requireValue(text[i++] === '@', 'BIB_EXPECTED_ENTRY');
    const kind = word();
    requireValue(!['string','preamble','comment'].includes(kind), 'BIB_DIRECTIVE_UNSUPPORTED');
    skip();
    const open = text[i++];
    requireValue(open === '{' || open === '(', 'BIB_EXPECTED_OPEN');
    const close = open === '{' ? '}' : ')';
    const start = i;
    while (i < text.length && !/[,{}()\n]/.test(text[i])) i++;
    requireValue(text[i] === ',', 'BIB_INVALID_KEY');
    const key = text.slice(start,i++).trim();
    const fields = [], seen = new Set();
    skip();
    while (text[i] !== close) {
      const name = word();
      requireValue(!seen.has(name), 'BIB_DUPLICATE_FIELD');
      seen.add(name);
      requireValue(seen.size <= 2048, 'TOO_MANY_FIELDS');
      skip();
      requireValue(text[i++] === '=', 'BIB_EXPECTED_EQUALS');
      skip();
      fields.push([name,value()]);
      skip();
      if (text[i] === close) break;
      requireValue(text[i++] === ',', 'BIB_CONCAT_OR_MISSING_COMMA');
      skip();
    }
    i++;
    records.push({kind,key,fields});
    limit(records);
    skip();
  }
  return records;
}

// Mirror the escaping in C's formats.rs without a TeX interpreter.
export function unescapeBib(value, warn) {
  const macros = {textbackslash:'\\', textasciitilde:'~', textasciicircum:'^'};
  return value.replace(/\{\\(textbackslash|textasciitilde|textasciicircum)\{\}\}|\\([{}&%#_$])|\\[a-zA-Z]+|\\./g,
    (token,macro,escaped) => {
      if (macro) return macros[macro];
      if (escaped) return escaped;
      warn('TEX_COMMAND_LITERAL');
      return token;
    });
}

function splitTop(value, delimiter) {
  const parts = [];
  let depth = 0, start = 0;
  for (let i=0; i<value.length; i++) {
    if (value[i] === '\\') {i++; continue;}
    if (value[i] === '{') depth++;
    else if (value[i] === '}') depth--;
    else if (!depth && value.slice(i,i+delimiter.length).toLowerCase() === delimiter) {
      parts.push(value.slice(start,i).trim());
      i += delimiter.length-1;
      start = i+1;
    }
  }
  parts.push(value.slice(start).trim());
  return parts;
}

export function people(values, ris, warn) {
  const names = ris ? values : values.flatMap(v => splitTop(v.replace(/\s+/g,' '),' and '));
  requireValue(names.length <= 512, 'TOO_MANY_CREATORS');
  return names.map(name => {
    const clean = v => ris ? v.trim() : unescapeBib(v.trim().replace(/^\{([\s\S]*)\}$/,'$1'),warn);
    const parts = (ris ? name.split(',') : splitTop(name,',')).map(clean);
    if (ris && name.endsWith(',')) {
      warn('RIS_TRAILING_COMMA_LITERAL');
      return {literal:name.slice(0,-1).trim()};
    }
    if (parts.length < 2 || parts.length > 3 || parts.some(v => !v)) {
      warn('UNSTRUCTURED_NAME_AS_LITERAL');
      return {literal:clean(name)};
    }
    warn('NAME_PARTICLES_NOT_RECOVERABLE');
    const [family,second,third] = parts;
    const given = ris ? second : third || second;
    const suffix = ris ? third : third && second;
    return {family,given,...(suffix && {suffix})};
  });
}
