// TeX Live 2023, citation-style-language revision 65878. Keep upstream assets external.
export const engine = 'citeproc-lua@0.3.0';
const styles = [
  ['apa','APA 第 7 版','2022-08-11T09:14:19-04:00','en-US','e908e55f78eb5edd345973562dc1cdb406d88251e7b28d321073d47a49a983b2'],
  ['ieee','IEEE','2021-05-07T00:52:46+10:00','en-US','ff7306d8ff0f612bfe39e7a5f6d84b72aeceb6f40909ecb57ba0e92c62c3e147'],
  ['nature','Nature','2022-07-02T09:18:26-04:00','en-GB','402f1ff9646f5330cbcd0e89f604f2ed5db6a4a06477ab142d7769dc3b1ed1d7'],
].map(([key,label,updated,locale,sha256]) => Object.freeze({
  key,label,updated,locale,sha256,styleId:'http://www.zotero.org/styles/' + key,
  cslVersion:'1.0',license:'CC-BY-SA-3.0',available:true,
}));
export const catalog = Object.freeze([...styles,
  ...['2025','2015'].map(year => Object.freeze({key:'gbt-'+year,
    label:'GB/T 7714—'+year+'（缺少已核验样式）',available:false})),
]);
export function getStyle(key) {
  const style = styles.find(x => x.key === key);
  if (!style) throw new Error('CSL_STYLE_UNAVAILABLE');
  return style;
}
export const localeHashes = Object.freeze({
  'zh-CN':'6536b1c983b5c574de5edd7a3ae6b7a12be270ad8dc7fcc15213a5c09bd566d8',
  'en-US':'8cf4558f0abec5b36b27424e25bc12b6247633ab6645577c9b2e695900515ae6',
  'en-GB':'cf6fc053ecbc1fd55ec94c34b20d8c1780ec106dc41ab35b8e2989f6ded4679e',
});
