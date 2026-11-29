// Static checks on the artifact-mark disclosure (row 303, design
// docs/design-provenance-watermark.md §6.1): every artifact carries a job id,
// so the site must say so, must say a job id is not an address, and must point
// at the retention window and the restricted resolution path.
//
// Run: node --test website/tests/provenance-disclosure.test.js
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join as joinPath } from "node:path";

const HERE = dirname(fileURLToPath(import.meta.url));
const SITE = joinPath(HERE, "..");
const read = (rel) => readFileSync(joinPath(SITE, rel), "utf8");
const squash = (s) => s.replace(/\s+/g, " ").trim();

test("the AI page discloses that artifacts carry a job-id mark", () => {
  const page = squash(read("ai.html"));
  assert.match(page, /id="artifact-marks"/, "a dedicated disclosure section must exist");
  assert.match(
    page,
    /invisible mark holding its own job id/i,
    "the mark must be described as carrying the job id"
  );
  assert.match(
    page,
    /survive cropping, resizing and a JPEG re-encode/i,
    "the durability claim must be stated where the mark is disclosed"
  );
});

test("the disclosure says a job id is not an identity, and names who can resolve it", () => {
  const page = squash(read("ai.html"));
  assert.match(page, /A job id is a number, not an address/i);
  assert.match(
    page,
    /GET \/job\/.*not.*who requested it/i,
    "the public read must be described as not returning the requester"
  );
  assert.match(
    page,
    /only to an operator call/i,
    "the operator-only resolution path must be stated"
  );
  assert.match(page, /abuse and lawful-request process/i);
});

test("the retention window and the policy link are on the disclosure", () => {
  const page = squash(read("ai.html"));
  assert.match(page, /12 months/i, "the retention window must be written down");
  assert.match(page, /href="abuse"/, "the disclosure must link to the policy page");
  const abuse = squash(read("abuse.html"));
  assert.match(abuse, /12 months/i, "the policy page carries the same window");
});

test("the disclosure never claims artifacts are anonymous or untraceable", () => {  const page = squash(read("ai.html"));
  assert.doesNotMatch(
    page,
    /artifacts? (?:are|is) (?:fully )?anonymous/i,
    "the page must not claim artifacts are anonymous"
  );
  assert.doesNotMatch(
    page,
    /cannot be traced/i,
    "the page must not claim artifacts cannot be traced"
  );
});

test("the page documents the public verifier and what false really means (row 302)", () => {
  const page = squash(read("ai.html"));
  assert.match(page, /POST \/v1\/provenance\/image/, "the image verifier route must be named");
  assert.match(page, /POST \/v1\/provenance\/audio/, "the audio verifier route must be named");
  assert.match(
    page,
    /verified: false means the mark could not be read/i,
    "the false verdict must be defined as an unreadable mark"
  );
  assert.match(
    page,
    /does ?not mean the artifact is not ours/i,
    "the page must explicitly refuse the 'not ours' reading"
  );
  assert.doesNotMatch(
    page,
    /verified: false means (?:the artifact is |it is )?(?:not ours|fake)/i,
    "a false verdict must never be presented as proof of fakery"
  );
});
