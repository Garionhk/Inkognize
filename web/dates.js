// Finds a day, a month or a span of days in what someone typed, in English or Chinese.
// Days are "2026-12-24", in the time zone of this device.

const MONTHS = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const NAME = "(jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?|sept?(?:ember)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)\\.?";
const DAY = "(\\d{1,2})(?:st|nd|rd|th)?";
const month = (name) => MONTHS.indexOf(name.slice(0, 3).toLowerCase()) + 1;

export const iso = (date) => [date.getFullYear(), date.getMonth() + 1, date.getDate()].map((n) => String(n).padStart(2, "0")).join("-");
export const fromIso = (day) => new Date(...day.split("-").map((n, i) => Number(n) - (i === 1 ? 1 : 0)));
export const plusDays = (day, n) => {
  const d = fromIso(day);
  return iso(new Date(d.getFullYear(), d.getMonth(), d.getDate() + n));
};
/** The first and last day of a month, which starts at 1. */
export const wholeMonth = (y, m) => ({ from: iso(new Date(y, m - 1, 1)), to: iso(new Date(y, m, 0)) });
/** Monday to Sunday. */
export function wholeWeek(day) {
  const monday = plusDays(day, -((fromIso(day).getDay() + 6) % 7));
  return { from: monday, to: plusDays(monday, 6) };
}

/**
 * Read a date in a text. Returns the days and the words around it, or null.
 * Without a year it is the last such day, since photos are never from the future.
 */
export function readDates(text, now = new Date(), dayFirst = true) {
  const today = iso(now);
  const one = (y, m, d) => {
    const make = (year) => {
      const date = new Date(year, m - 1, d);
      return date.getMonth() === m - 1 && date.getDate() === d ? iso(date) : null;
    };
    if (y) return make(y < 100 ? 2000 + y : y);
    // The 29th of February is only found in a leap year.
    for (let year = now.getFullYear(); year > now.getFullYear() - 5; year--) {
      const day = make(year);
      if (day && day <= today) return day;
    }
    return null;
  };
  const single = (day) => day && { from: day, to: day };
  const span = (a, b) => a && b && (a <= b ? { from: a, to: b } : null);
  const all = (y, m) => {
    if (m < 1 || m > 12) return null;
    return wholeMonth(y || (m > now.getMonth() + 1 ? now.getFullYear() - 1 : now.getFullYear()), m);
  };
  const n = (x) => (x ? Number(x) : 0);
  const week = (back) => wholeWeek(plusDays(today, -7 * back));
  const month0 = (back) => { const d = new Date(now.getFullYear(), now.getMonth() - back, 1); return wholeMonth(d.getFullYear(), d.getMonth() + 1); };
  const slash = (a, b, y) => (a > 12 || (dayFirst && b <= 12) ? one(y, b, a) : one(y, a, b));

  const rules = [
    [/(?:(\d{4})\s*年\s*)?(?<!\d)(\d{1,2})\s*月\s*(\d{1,2})\s*[日號号]?\s*[-–—~至到]\s*(\d{1,2})\s*[日號号]/, (m) => span(one(n(m[1]), n(m[2]), n(m[3])), one(n(m[1]), n(m[2]), n(m[4])))],
    [/(?<!\d)(\d{4})[-/.](\d{1,2})[-/.](\d{1,2})(?!\d)/, (m) => single(one(n(m[1]), n(m[2]), n(m[3])))],
    [/(?:(\d{4})\s*年\s*)?(?<!\d)(\d{1,2})\s*月\s*(\d{1,2})\s*[日號号]/, (m) => single(one(n(m[1]), n(m[2]), n(m[3])))],
    [/(\d{4})\s*年\s*(\d{1,2})\s*月/, (m) => all(n(m[1]), n(m[2]))],
    [/(?<!\d)(\d{1,2})\s*月(?!\s*\d)/, (m) => all(0, n(m[1]))],
    [new RegExp(`\\b${DAY}\\s*[-–]\\s*${DAY}\\s+${NAME}(?:,?\\s+(\\d{4}))?(?![\\w])`, "i"), (m) => span(one(n(m[4]), month(m[3]), n(m[1])), one(n(m[4]), month(m[3]), n(m[2])))],
    [new RegExp(`\\b${DAY}\\s+(?:of\\s+)?${NAME}(?:,?\\s+(\\d{4}))?(?![\\w])`, "i"), (m) => single(one(n(m[3]), month(m[2]), n(m[1])))],
    [new RegExp(`\\b${NAME}\\s+${DAY}(?!\\d)(?:,?\\s+(\\d{4}))?(?![\\w])`, "i"), (m) => single(one(n(m[3]), month(m[1]), n(m[2])))],
    [new RegExp(`(?<!\\d(?:st|nd|rd|th)?\\s+)\\b${NAME}\\s+(\\d{4})(?!\\d)`, "i"), (m) => all(n(m[2]), month(m[1]))],
    [/(?<![\d/])(\d{1,2})\/(\d{1,2})(?:\/(\d{4}|\d{2}))?(?![\d/])/, (m) => single(slash(n(m[1]), n(m[2]), n(m[3])))],
    [/\btoday\b|今[天日]/i, () => single(today)],
    [/\byesterday\b|[昨尋][天日]/i, () => single(plusDays(today, -1))],
    [/\bthis week\b|[這本这](?:個|个)?(?:星期|週|周|禮拜)/i, () => week(0)],
    [/\blast week\b|上(?:個|个)?(?:星期|週|周|禮拜)/i, () => week(1)],
    [/\bthis month\b|本月|[這这][個个]月/i, () => month0(0)],
    [/\blast month\b|上[個个]?月/i, () => month0(1)],
    // A month alone could also be a word or a name, so nothing may stand beside it.
    [new RegExp(`^\\s*${NAME}\\s*$`, "i"), (m) => all(0, month(m[1]))],
  ];

  const read = (part) => {
    for (const [pattern, days] of rules) {
      const hit = pattern.exec(part);
      const found = hit && days(hit);
      if (found) return { ...found, start: hit.index, end: hit.index + hit[0].length };
    }
    return null;
  };
  const first = read(text);
  if (!first) return null;
  const tidy = (words) => words.replace(/\s+/g, " ").trim();
  // "24 Dec to 27 Dec": both sides of the date found first.
  const join = "(?:to|until|till|[-–—~至到])";
  const after = new RegExp(`^\\s*${join}\\s*`, "i").exec(text.slice(first.end));
  const before = new RegExp(`\\s*${join}\\s*$`, "i").exec(text.slice(0, first.start));
  if (after) {
    const rest = text.slice(first.end + after[0].length);
    const second = read(rest);
    if (second?.start === 0 && first.from <= second.to) return { from: first.from, to: second.to, rest: tidy(`${text.slice(0, first.start)} ${rest.slice(second.end)}`) };
  }
  if (before) {
    const rest = text.slice(0, before.index);
    const second = read(rest);
    if (second?.end === rest.length && second.from <= first.to) return { from: second.from, to: first.to, rest: tidy(`${rest.slice(0, second.start)} ${text.slice(first.end)}`) };
  }
  return { from: first.from, to: first.to, rest: tidy(`${text.slice(0, first.start)} ${text.slice(first.end)}`) };
}
