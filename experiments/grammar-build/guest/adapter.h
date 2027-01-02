// Compiled as a translation unit with -Dtree_sitter_NAME=raw_language.
// The scanner is compiled separately, exactly as shipped.
#include "parser.c"

typedef struct {
  TSLexer lexer;
  uint32_t used, available, request, mark;
  uint8_t ahead[64];
} BufferedLexer;
_Static_assert(sizeof(TSLexer) == 32, "unexpected wasm lexer ABI");

static void (*host_advance)(TSLexer *, bool);
static bool (*host_eof)(const TSLexer *);

static void buffered_advance(TSLexer *lexer, bool skip) {
  BufferedLexer *b = (BufferedLexer *)lexer;
  if (!skip && b->used < b->available) {
    uint8_t c = b->ahead[b->used];
    if (c && c < 128) {
      lexer->lookahead = c;
      b->used++;
      return;
    }
  }
  b->request = 1;
  host_advance(lexer, skip);
}

static bool buffered_eof(const TSLexer *lexer) {
  return !lexer->lookahead && host_eof(lexer);
}

#ifdef LOCAL_MARK
static void (*host_mark)(TSLexer *);
static void local_mark(TSLexer *lexer) {
  BufferedLexer *b = (BufferedLexer *)lexer;
  b->mark = b->used + 1;
}
#endif

// Tree-sitter invokes one lexer at a time in each store.
static void install(TSLexer *l) {
#ifdef LOCAL_MARK
  host_mark = l->mark_end;
  l->mark_end = local_mark;
#endif
  host_advance = l->advance;
  host_eof = l->eof;
  l->advance = buffered_advance;
  l->eof = buffered_eof;
}

static void restore(TSLexer *l) {
#ifdef LOCAL_MARK
  l->mark_end = host_mark;
#endif
  l->advance = host_advance;
  l->eof = host_eof;
}

static bool lex_buffered(TSLexer *l, TSStateId state) {
  install(l);
  bool result = raw_language()->lex_fn(l, state);
  restore(l);
  return result;
}

static bool scan_buffered(void *scanner, TSLexer *l, const bool *valid) {
  install(l);
  bool result = raw_language()->external_scanner.scan(scanner, l, valid);
  restore(l);
  return result;
}

const TSLanguage *adapter_language(void) __asm__(EXPORT_NAME);
const TSLanguage *adapter_language(void) {
  static TSLanguage language;
  language = *raw_language();
  language.lex_fn = lex_buffered;
  if (language.external_scanner.scan) language.external_scanner.scan = scan_buffered;
  return &language;
}
