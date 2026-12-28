// Run with: node tests/dates.mjs
import assert from "node:assert/strict";
import { readDates, wholeWeek } from "../web/dates.js";

const now = new Date(2026, 11, 27, 9);
const is = (text, from, to = from, rest = "", dayFirst = true) => assert.deepEqual(readDates(text, now, dayFirst), { from, to, rest }, text);
is("24 Dec", "2026-12-24");
is("Dec 24", "2026-12-24");
is("December 24th, 2025", "2025-12-24");
is("the 3rd of March", "2026-03-03", "2026-03-03", "the");
is("30 Dec", "2025-12-30"); // Not in the future.
is("29 Feb", "2024-02-29");
is("2026-12-24", "2026-12-24");
is("24/12", "2026-12-24");
is("12/24", "2026-12-24");
is("3/4", "2026-04-03");
is("3/4", "2026-03-04", undefined, "", false);
is("24-27 Dec", "2026-12-24", "2026-12-27");
is("24 Dec to 27 Dec", "2026-12-24", "2026-12-27");
is("2026-11-30 – 2026-12-02", "2026-11-30", "2026-12-02");
is("1 Dec until today", "2026-12-01", "2026-12-27");
is("December", "2026-12-01", "2026-12-31");
is("Feb 2025", "2025-02-01", "2025-02-28");
is("12月24日", "2026-12-24");
is("2025年2月", "2025-02-01", "2025-02-28");
is("12月24日至12月26日", "2026-12-24", "2026-12-26");
is("12月24日至26日", "2026-12-24", "2026-12-26");
is("12月24-26日", "2026-12-24", "2026-12-26");
is("昨天 木油", "2026-12-26", undefined, "木油");
is("oil last week", "2026-12-14", "2026-12-20", "oil");
is("this week", "2026-12-21", "2026-12-27");
is("wood oil 24 Dec", "2026-12-24", undefined, "wood oil");
assert.deepEqual(wholeWeek("2026-12-27"), { from: "2026-12-21", to: "2026-12-27" });
for (const text of ["", "oil", "31 Feb 2026", "A01-12", "may I", "1200 for March", "version 2.10", "marching 4", "13/13", "march 45"]) assert.equal(readDates(text, now), null, text);
console.log("dates: ok");
