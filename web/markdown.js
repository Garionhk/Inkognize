/** Shows Markdown as elements. Everything in a note is inserted as text, never as HTML. */

const INLINE = /\\([!-\/:-@[-`{-~])|`([^`]+)`|!\[([^\]]*)\]\(([^)\s]+)\)|\[\[([^\]|]+)(?:\|([^\]]+))?\]\]|\[([^\]]+)\]\(<?((?<=<)[^>]+|[^)\s>]+)>?(?:\s+"[^"]*")?\)|<?(https?:\/\/[^\s<>)]+)>?|\*\*(.+?)\*\*|__(.+?)__|~~(.+?)~~|==(.+?)==|\*([^*\s][^*]*)\*|(?<![\p{L}\p{N}])_([^_]+)_(?![\p{L}\p{N}])/gu;
const ITEM = /^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$/;
const RULE = /^ {0,3}([-*_])( *\1){2,}\s*$/;
const FENCE = /^\s*(```|~~~)/;
const TABLE = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;

/** `picture` gives the address of a picture in the note, or null if there is none. */
export function markdown(h, text, picture) {
  const link = (address, words) => (/^(https?:|mailto:)/i.test(address) ? h("a", { href: address, target: "_blank", rel: "noreferrer noopener" }, words) : h("u", {}, words));

  function inline(line) {
    const out = [];
    let at = 0;
    for (const m of line.matchAll(INLINE)) {
      out.push(line.slice(at, m.index));
      at = m.index + m[0].length;
      if (m[1]) out.push(m[1]);
      else if (m[2]) out.push(h("code", {}, m[2]));
      else if (m[4]) {
        const src = picture(m[4]);
        out.push(src ? h("img", { src, alt: m[3], loading: "lazy" }) : link(m[4], m[3] || m[4]));
      } else if (m[5]) out.push(h("u", {}, m[6] ?? m[5]));
      else if (m[7]) out.push(link(m[8], inline(m[7])));
      else if (m[9]) out.push(link(m[9], m[9]));
      else if (m[10] ?? m[11]) out.push(h("strong", {}, inline(m[10] ?? m[11])));
      else if (m[12]) out.push(h("s", {}, inline(m[12])));
      else if (m[13]) out.push(h("mark", {}, inline(m[13])));
      else out.push(h("em", {}, inline(m[14] ?? m[15])));
    }
    out.push(line.slice(at));
    return out;
  }
  const lines = (list) => list.flatMap((line, i) => [i > 0 && h("br"), ...inline(line.trim())]);
  const cells = (line) => line.trim().replace(/^\||\|$/g, "").split(/(?<!\\)\|/).map((c) => c.trim());

  function blocks(rows, deep = 0) {
    const out = [];
    let i = 0;
    const starts = (row) => !row.trim() || FENCE.test(row) || RULE.test(row) || ITEM.test(row) || /^\s*(#{1,6}\s|>)/.test(row);
    while (i < rows.length) {
      const row = rows[i];
      const heading = /^\s*(#{1,6})\s+(.*?)\s*#*$/.exec(row);
      const item = ITEM.exec(row);
      if (!row.trim()) {
        i++;
      } else if (FENCE.test(row)) {
        const mark = FENCE.exec(row)[1];
        const code = [];
        for (i++; i < rows.length && !rows[i].trim().startsWith(mark); i++) code.push(rows[i]);
        i++;
        out.push(h("pre", {}, h("code", {}, code.join("\n"))));
      } else if (RULE.test(row)) {
        out.push(h("hr"));
        i++;
      } else if (heading) {
        // The page has its own title above.
        out.push(h(`h${Math.min(6, heading[1].length + 1)}`, {}, inline(heading[2])));
        i++;
      } else if (/^\s*>/.test(row) && deep < 8) {
        const inner = [];
        for (; i < rows.length && /^\s*>/.test(rows[i]); i++) inner.push(rows[i].replace(/^\s*> ?/, ""));
        out.push(h("blockquote", {}, blocks(inner, deep + 1)));
      } else if (item && deep < 8) {
        const ordered = /\d/.test(item[2]);
        const indent = item[1].length;
        const list = h(ordered ? "ol" : "ul", ordered ? { start: parseInt(item[2]) } : {});
        while (i < rows.length) {
          const next = ITEM.exec(rows[i]);
          if (!next || next[1].length > indent + 1 || next[1].length < indent || /\d/.test(next[2]) !== ordered) break;
          const inner = [];
          const inside = (r) => r.length - r.trimStart().length > indent;
          for (i++; i < rows.length; i++) {
            const last = !rows[i].trim() && !(rows[i + 1]?.trim() && inside(rows[i + 1]));
            if (last || (rows[i].trim() && !inside(rows[i]))) break;
            inner.push(rows[i]);
          }
          const box = /^\[(.)\]\s+(.*)$/u.exec(next[3]);
          const rest = blocks(inner, deep + 1);
          list.append(box ? h("li", { class: "task" }, h("input", { type: "checkbox", checked: box[1] !== " ", disabled: true }), h("div", {}, inline(box[2]), rest)) : h("li", {}, inline(next[3]), rest));
          // Lists may have an empty line between their items.
          if (!rows[i]?.trim() && ITEM.exec(rows[i + 1] ?? "")?.[1].length === indent) i++;
        }
        out.push(list);
      } else if (row.includes("|") && TABLE.test(rows[i + 1] ?? "") && rows[i + 1].includes("-")) {
        const head = cells(row);
        const body = [];
        for (i += 2; i < rows.length && rows[i].includes("|") && rows[i].trim(); i++) body.push(cells(rows[i]));
        out.push(h("div", { class: "wide-table" }, h("table", {}, h("thead", {}, h("tr", {}, head.map((c) => h("th", {}, inline(c))))),
          h("tbody", {}, body.map((r) => h("tr", {}, head.map((_, n) => h("td", {}, inline(r[n] ?? "")))))))));
      } else {
        const words = [row];
        for (i++; i < rows.length && !starts(rows[i]); i++) words.push(rows[i]);
        out.push(h("p", {}, lines(words)));
      }
    }
    return out;
  }
  return blocks(text.replaceAll("\t", "    ").split("\n"));
}
