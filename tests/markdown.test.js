import test from 'node:test';
import assert from 'node:assert/strict';
import { renderMarkdown } from '../src/renderer/js/markdown.js';

test('escapes HTML in input', () => {
  const html = renderMarkdown('<script>alert(1)</script>');
  assert.doesNotMatch(html, /<script>/);
  assert.match(html, /&lt;script&gt;/);
});

test('quoted text gets dialogue styling', () => {
  const html = renderMarkdown('She said "hello there" softly.');
  assert.match(html, /<span class='md-quote'>"hello there"<\/span>/);
});

test('CJK quotes get dialogue styling', () => {
  assert.match(renderMarkdown('彼女は「こんにちは」と言った。'), /<span class='md-quote'>「こんにちは」<\/span>/);
  assert.match(renderMarkdown('『二重かぎ括弧』も対話。'), /<span class='md-quote'>『二重かぎ括弧』<\/span>/);
  assert.match(renderMarkdown('她说：“你好。”'), /<span class='md-quote'>“你好。”<\/span>/);
  // Unpaired brackets stay plain
  assert.doesNotMatch(renderMarkdown('片方だけ「の括弧'), /md-quote/);
});

test('single asterisk italic is action text', () => {
  const html = renderMarkdown('*walks to the door*');
  assert.match(html, /<em class='md-action'>walks to the door<\/em>/);
});

test('asterisk-quoted is italic dialogue', () => {
  const html = renderMarkdown('*"whispered words"*');
  // Inner quote span nesting is fine — both carry the dialogue color
  assert.match(html, /<em class='md-quote'>.*"whispered words".*<\/em>/);
});

test('bold, headers, code, blockquote, lists, hr', () => {
  assert.match(renderMarkdown('**bold**'), /<strong>bold<\/strong>/);
  assert.match(renderMarkdown('## Title'), /<h2>Title<\/h2>/);
  assert.match(renderMarkdown('`code`'), /<code>code<\/code>/);
  assert.match(renderMarkdown('> quoted'), /<blockquote>quoted<\/blockquote>/);
  // Consecutive "> " lines merge into a single blockquote
  const merged = renderMarkdown('> one\n> two\nafter');
  assert.match(merged, /<blockquote>one<br>two<\/blockquote>/);
  assert.equal((merged.match(/<blockquote>/g) ?? []).length, 1);
  assert.match(merged, /<p>after<\/p>|after/);
  // A blank line ends the quote
  assert.equal((renderMarkdown('> a\n\n> b').match(/<blockquote>/g) ?? []).length, 2);
  assert.match(renderMarkdown('- item'), /<ul>\n<li>item<\/li>\n<\/ul>/);
  assert.match(renderMarkdown('1. first'), /<ol>\n<li>first<\/li>\n<\/ol>/);
  assert.match(renderMarkdown('---'), /<hr>/);
});

test('fenced code blocks preserve content without inline formatting', () => {
  const html = renderMarkdown('```\n*not italic* "not quote"\n```');
  assert.match(html, /<pre><code>\*not italic\* "not quote"<\/code><\/pre>/);
});

test('inline code protects content from formatting', () => {
  const html = renderMarkdown('use `*args*` here');
  assert.match(html, /<code>\*args\*<\/code>/);
  assert.doesNotMatch(html, /md-action/);
});

test('plain numbers are untouched', () => {
  const html = renderMarkdown('there are 3 things and 7 others');
  assert.match(html, /there are 3 things and 7 others/);
});

test('paragraphs and line breaks', () => {
  const html = renderMarkdown('line one\nline two\n\nnew paragraph');
  assert.match(html, /<p>line one<br>line two<\/p>/);
  assert.match(html, /<p>new paragraph<\/p>/);
});

test('markdown links render as anchors, http(s) only', () => {
  const html = renderMarkdown('See [the docs](https://example.com/docs) here');
  assert.match(html, /<a class='md-link' href='https:\/\/example\.com\/docs'>the docs<\/a>/);
  // Non-http schemes stay literal text
  const bad = renderMarkdown('[click](javascript:alert(1))');
  assert.doesNotMatch(bad, /<a /);
});

test('bare URLs autolink and keep query entities escaped', () => {
  const html = renderMarkdown('visit https://example.com/a?b=1&c=2 today');
  assert.match(html, /<a class='md-link' href='https:\/\/example\.com\/a\?b=1&amp;c=2'>/);
  // Trailing punctuation is not part of the link
  const trail = renderMarkdown('go to https://example.com.');
  assert.match(trail, /href='https:\/\/example\.com'/);
  assert.doesNotMatch(trail, /href='https:\/\/example\.com\.'/);
});

test('links cannot break out of the href attribute', () => {
  const html = renderMarkdown("[x](https://e.com/'onclick='alert(1))");
  assert.doesNotMatch(html, /onclick='alert/);
  assert.match(html, /&#39;onclick=&#39;/);
});

test('strikethrough', () => {
  assert.match(renderMarkdown('~~gone~~'), /<s>gone<\/s>/);
});

test('pipe tables render with scroll wrapper and alignment classes', () => {
  const html = renderMarkdown('| Name | Score |\n|:---|---:|\n| Ann | 3 |\n| Bo | 12 |');
  assert.match(html, /<div class='md-table-wrap'><table class='md-table'>/);
  assert.match(html, /<th>Name<\/th><th class='md-right'>Score<\/th>/);
  assert.match(html, /<td>Ann<\/td><td class='md-right'>3<\/td>/);
  assert.match(html, /<td>Bo<\/td>/);
});

test('lines with pipes but no separator are not tables', () => {
  const html = renderMarkdown('either | or');
  assert.doesNotMatch(html, /<table/);
  assert.match(html, /<p>either \| or<\/p>/);
});

test('a table stops at prose that merely contains a pipe', () => {
  const html = renderMarkdown('| A | B |\n|---|---|\n| 1 | 2 |\nEither this | or that | or the other.');
  assert.match(html, /<td>1<\/td><td>2<\/td>/);
  assert.doesNotMatch(html, /<td>Either/);
  assert.match(html, /<p>Either this \| or that \| or the other\.<\/p>/);
  // Rows without a leading pipe still join when the column count matches
  const bare = renderMarkdown('A | B\n--|--\n1 | 2\n3 | 4');
  assert.match(bare, /<td>3<\/td><td>4<\/td>/);
});

test('headings go up to h6', () => {
  assert.match(renderMarkdown('##### Five'), /<h5>Five<\/h5>/);
  assert.match(renderMarkdown('###### Six'), /<h6>Six<\/h6>/);
  assert.doesNotMatch(renderMarkdown('####### Seven'), /<h\d>/);
});

test('nested lists indent into nested elements', () => {
  const html = renderMarkdown('- top\n  - inner\n- top2');
  assert.match(html, /<ul>\n<li>top<\/li>\n<ul>\n<li>inner<\/li>\n<\/ul>\n<li>top2<\/li>\n<\/ul>/);
});

test('fenced code with language gets highlighting and language class', () => {
  const html = renderMarkdown('```js\nconst x = 42 // answer\n```');
  assert.match(html, /<code class='md-lang-javascript'>/);
  assert.match(html, /<span class='tok-keyword'>const<\/span>/);
  assert.match(html, /<span class='tok-number'>42<\/span>/);
  assert.match(html, /<span class='tok-comment'>\/\/ answer<\/span>/);
});

test('python and json highlighting', () => {
  const py = renderMarkdown('```python\ndef f():\n    return None  # noop\n```');
  assert.match(py, /<span class='tok-keyword'>def<\/span>/);
  assert.match(py, /<span class='tok-comment'># noop<\/span>/);
  const json = renderMarkdown('```json\n{"a": true, "n": 1.5}\n```');
  assert.match(json, /<span class='tok-string'>"a"<\/span>/);
  assert.match(json, /<span class='tok-keyword'>true<\/span>/);
});

test('highlighting is XSS-safe', () => {
  const html = renderMarkdown('```html\n<img src=x onerror=alert(1)>\n```');
  assert.doesNotMatch(html, /<img/);
  assert.match(html, /&lt;img/);
  const js = renderMarkdown('```js\nconst s = "</code><img src=x onerror=alert(1)>"\n```');
  assert.doesNotMatch(js, /<img/);
});

test('unknown languages fall back to escaped plain text', () => {
  const html = renderMarkdown('```brainfuck\n<+++>\n```');
  assert.match(html, /&lt;\+\+\+&gt;/);
  assert.doesNotMatch(html, /tok-/);
});

test('code blocks carry a copy button', () => {
  const html = renderMarkdown('```\nhello\n```');
  assert.match(html, /<button class='md-code-copy' type='button' aria-label='Copy code'>Copy<\/button>/);
  assert.match(html, /<span class='md-code-lang'><\/span>/);
});

test('inline code inside a link label renders as code, not as a placeholder index', () => {
  const html = renderMarkdown('See [`fs.readFile`](https://nodejs.org/api/fs.html) and [the `path` docs](https://nodejs.org/api/path.html).');
  assert.match(html, /<a class='md-link' href='https:\/\/nodejs\.org\/api\/fs\.html'><code>fs\.readFile<\/code><\/a>/);
  assert.match(html, /<a class='md-link' href='https:\/\/nodejs\.org\/api\/path\.html'>the <code>path<\/code> docs<\/a>/);
  assert.doesNotMatch(html, /\x00/);
});

test('NUL characters in the text cannot spoof an inline placeholder', () => {
  // "\x000\x00" is what renderInline substitutes for its first protected span
  const html = renderMarkdown('a \x000\x00 b `real`');
  assert.equal(html, '<p>a 0 b <code>real</code></p>');
  assert.doesNotMatch(renderMarkdown('[x](https://a.example/\x000\x00) `c`'), /\x00/);
});

test('numbered lists keep their numbers across blank lines and code blocks', () => {
  // Each item separated by a blank line is its own list: it must not restart at 1
  const loose = renderMarkdown('1. first\n\n2. second\n\n3. third');
  assert.match(loose, /<ol>\n<li>first<\/li>/);
  assert.match(loose, /<ol start='2'>\n<li>second<\/li>/);
  assert.match(loose, /<ol start='3'>\n<li>third<\/li>/);
  // A code block under a step, then the next step
  const steps = renderMarkdown('1. Install:\n   ```bash\n   npm i\n     --save\n   ```\n2. Run it');
  assert.match(steps, /<ol start='2'>\n<li>Run it<\/li>/);
  // ...and the code loses the indentation it only had to sit under the item
  assert.match(steps, /<code class='md-lang-bash'>npm i\n {2}--save<\/code>/);
  assert.match(renderMarkdown('3. three\n4. four'), /<ol start='3'>\n<li>three<\/li>\n<li>four<\/li>\n<\/ol>/);
  // Indented text under an item belongs to it
  assert.equal(renderMarkdown('1. Step one\n   more of it\n2. Step two'), '<ol>\n<li>Step one<br>more of it</li>\n<li>Step two</li>\n</ol>');
});

test('emphasis: nesting, underscores, and asterisks that are not emphasis', () => {
  assert.equal(
    renderMarkdown('**bold with *em* inside**'),
    "<p><strong>bold with <em class='md-action'>em</em> inside</strong></p>"
  );
  assert.equal(renderMarkdown('area = 2 * 3 * 4'), '<p>area = 2 * 3 * 4</p>');
  assert.equal(renderMarkdown('a ** b ** c'), '<p>a ** b ** c</p>');
  assert.match(renderMarkdown('this is _italic_ and __bold__'), /<em class='md-action'>italic<\/em> and <strong>bold<\/strong>/);
  // Underscores inside words are part of the name
  assert.equal(renderMarkdown('call my_var_name and other_thing_'), '<p>call my_var_name and other_thing_</p>');
  assert.match(renderMarkdown('***both***'), /<em class='md-action'><strong>both<\/strong><\/em>/);
});

test('bare-URL autolink keeps text after angle brackets and stops at quotes', () => {
  assert.equal(
    renderMarkdown('Visit https://example.com>hello world'),
    "<p>Visit <a class='md-link' href='https://example.com'>https://example.com</a>&gt;hello world</p>"
  );
  assert.equal(
    renderMarkdown("See https://example.com's docs"),
    "<p>See <a class='md-link' href='https://example.com'>https://example.com</a>'s docs</p>"
  );
  assert.equal(
    renderMarkdown('Visit https://example.com"hello"'),
    "<p>Visit <a class='md-link' href='https://example.com'>https://example.com</a><span class='md-quote'>\"hello\"</span></p>"
  );
});

test('unclosed double quote does not suffer quadratic backtracking', () => {
  const start = performance.now();
  const input = `"${'a'.repeat(30_000)}`;
  const html = renderMarkdown(input);
  assert.ok(performance.now() - start < 500, 'quote scan should run in linear time');
  assert.equal(html, `<p>${input}</p>`);
});
