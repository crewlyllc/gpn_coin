// Static checks on the published abuse / lawful-request policy (row 305).
// Run: node --test website/tests/abuse-policy.test.js
//
// The point of these tests is the owner rule in docs/ABUSE-POLICY.md §5: the page
// may publish the permitted wording, and it must not state any of the claims the
// policy forbids unless they sit inside the explicit "what we do not claim" block.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, existsSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join as joinPath } from "node:path";

const HERE = dirname(fileURLToPath(import.meta.url));
const SITE = joinPath(HERE, "..");
const read = (rel) => readFileSync(joinPath(SITE, rel), "utf8");
const squash = (s) => s.replace(/\s+/g, " ").trim();

const ABUSE_PATH = joinPath(SITE, "abuse.html");

test("the policy page exists and is reachable from contact", () => {
  assert.ok(existsSync(ABUSE_PATH), "website/abuse.html must exist");
  const contact = read("contact.html");
  assert.match(contact, /href="abuse"/, "contact page must link to the policy");
});

test("the published intake is the owner's address with a subject that says what it is", () => {
  const page = read("abuse.html");
  assert.match(
    page,
    /mailto:crewlyllc@gmail\.com\?subject=GPN%20abuse%20report/,
    "the intake must be a mailto to the owner with subject 'GPN abuse report'",
  );
  const contact = read("contact.html");
  assert.match(contact, /mailto:crewlyllc@gmail\.com\?subject=GPN%20abuse%20report/);
});

test("the permitted wording is published verbatim from the policy", () => {
  const page = squash(read("abuse.html"));
  const permitted = squash(
    "Generated images and audio carry an invisible mark identifying the GPN job that produced them. " +
      "If you believe an artifact was produced through GPN for an unlawful purpose, contact us with " +
      "the file; we can verify the mark and, where a job record still exists (12 months), provide a " +
      "signed record of the request.",
  );
  assert.ok(page.includes(permitted), "the §5 permitted wording must appear unchanged");
});

test("the deadline and the retention window are stated on the page", () => {
  const page = squash(read("abuse.html"));
  assert.ok(page.includes("5 business days"), "the answer deadline must be stated");
  assert.ok(/12 months/.test(page), "the retention window must be stated");
  assert.ok(/signed export/i.test(page), "records are released as a signed export");
});

test("forbidden claims appear only inside the 'what we do not claim' block", () => {
  const page = read("abuse.html");
  const marker = page.indexOf('id="not-claimed"');
  assert.ok(marker > 0, "the page must carry an explicit 'what this page does not claim' block");
  for (const phrase of ["identify users", "cooperate with law enforcement", "cannot be removed"]) {
    const at = page.indexOf(phrase);
    assert.ok(at >= 0, `the policy's forbidden claim must be named: ${phrase}`);
    assert.ok(at > marker, `"${phrase}" may only appear in the not-claimed block`);
  }
});

test("the page does not promise to prevent misuse or to identify a person", () => {
  const page = squash(read("abuse.html"));
  assert.ok(page.includes("we hold an address, not an identity"));
  assert.ok(page.includes("attribution is after the fact"));
});

test("the sitemap lists the canonical /abuse URL", () => {
  const map = read("sitemap.xml");
  assert.match(map, /<loc>https:\/\/gpncoin\.ai\/abuse<\/loc>/);
});

test("the markdown policy names the same published intake", () => {
  const repo = joinPath(SITE, "..");
  const policy = readFileSync(joinPath(repo, "docs", "ABUSE-POLICY.md"), "utf8");
  assert.ok(policy.includes("gpncoin.ai/abuse"), "policy must point at the published page");
  assert.ok(policy.includes("crewlyllc@gmail.com"), "policy must name the published address");
  assert.ok(policy.includes("GPN abuse report"), "policy must name the subject line");
});
