#include <assert.h>
#include <stdlib.h>
#include <string.h>
#include <zlib.h>

#include "quickjs.h"

extern void mote_js_trim_idle(JSRuntime *,
                                 size_t (*)(const uint8_t *, size_t, uint8_t *, size_t),
                                 bool (*)(const uint8_t *, size_t, size_t, uint8_t *, size_t));

static size_t pack_source(const uint8_t *input, size_t len, uint8_t *out, size_t cap)
{
    uLongf size = cap;
    return compress2(out, &size, input, len, Z_BEST_SPEED) == Z_OK ? size : 0;
}

static bool unpack_source(const uint8_t *input, size_t len, size_t offset,
                          uint8_t *out, size_t size)
{
    z_stream decoder = {0};
    if (inflateInit(&decoder) != Z_OK)
        return false;
    decoder.next_in = (Bytef *)input;
    decoder.avail_in = len;
    uint8_t discard[4096];
    int status = Z_OK;
    while (offset && status == Z_OK) {
        uInt step = offset < sizeof(discard) ? offset : sizeof(discard);
        decoder.next_out = discard;
        decoder.avail_out = step;
        status = inflate(&decoder, Z_NO_FLUSH);
        offset -= step - decoder.avail_out;
    }
    decoder.next_out = out;
    decoder.avail_out = size;
    if (status == Z_OK)
        status = inflate(&decoder, Z_NO_FLUSH);
    bool success = !offset && !decoder.avail_out && (status == Z_OK || status == Z_STREAM_END);
    inflateEnd(&decoder);
    return success;
}

#define INNER "function inner() { return '한글'; }"
#define OUTER "function outer() { return " INNER "; }"
#define ARROW "x => x + 1"
#define CLASS "class Example { constructor() {} method() { return 3; } }"
#define DEFAULT_CLASS "class DefaultExample { field = 1; }"
#define DIRECT_EVAL "function evaluated() { return marker; }"

static const char program[] =
    "'prefix'; globalThis.outer = " OUTER ";\n"
    "globalThis.arrow = " ARROW ";\n"
    "globalThis.capture = ((n) => () => ++n)(5);\n"
    "globalThis.Example = " CLASS ";\n"
    "globalThis.DefaultExample = " DEFAULT_CLASS ";\n"
    "globalThis.evaluated = (() => { const marker = 17; return eval('("
    DIRECT_EVAL ")'); })();\n"
    "globalThis.generated = new Function('a', 'return a'); 'suffix';\n";

static JSValue evaluate(JSContext *ctx, const char *source, int flags)
{
    JSValue value = JS_Eval(ctx, source, strlen(source), "source-test.js", flags);
    assert(!JS_IsException(value));
    return value;
}

static void check_string(JSContext *ctx, const char *expression, const char *expected)
{
    JSValue result = evaluate(ctx, expression, JS_EVAL_TYPE_GLOBAL);
    size_t len = 0;
    const char *actual = JS_ToCStringLen(ctx, &len, result);
    assert(actual && len == strlen(expected) && memcmp(actual, expected, len) == 0);
    JS_FreeCString(ctx, actual);
    JS_FreeValue(ctx, result);
}

static void check_program(JSContext *ctx)
{
    check_string(ctx, "outer.toString()", OUTER);
    check_string(ctx, "outer().toString()", INNER);
    check_string(ctx, "arrow.toString()", ARROW);
    check_string(ctx, "String(capture())", "6");
    check_string(ctx,
        "(() => { const proto = { p4: 99 }; const first = Object.create(proto);"
        "const second = Object.create(proto); const both = [first,second];"
        "for (const target of both) for (let i=0;i<96;i++) target['p'+i] = i;"
        "for (let i=0;i<93;i++) delete first['p'+i];"
        "const sym = Symbol('p4'); first[sym] = 12; first.p97 = 97;"
        "return String(first.p4 === 99 && second.p4 === 4 && first.p95 === 95 &&"
        "first[sym] === 12 && first.p97 === 97 && !Object.hasOwn(first,'p4') &&"
        "Reflect.ownKeys(first).length === 5); })()",
        "true");
    check_string(ctx,
        "(() => { const table = Object.create(null); const key = Symbol.for('mote atom');"
        "table[key] = 1; for (let i=0;i<1500;i++) table['before'+i] = i;"
        "for (let i=0;i<1350;i++) delete table['before'+i];"
        "for (let i=0;i<1500;i++) table['after'+i] = i;"
        "return String(table.before1499 === 1499 && !Object.hasOwn(table,'before1349') &&"
        "table.after1499 === 1499 && table[Symbol.for('mote atom')] === 1); })()",
        "true");
    check_string(ctx, "Example.toString()", CLASS);
    check_string(ctx, "Example.prototype.method.toString()", "method() { return 3; }");
    check_string(ctx, "DefaultExample.toString()", DEFAULT_CLASS);
    check_string(ctx, "evaluated.toString()", DIRECT_EVAL);
    check_string(ctx, "String(evaluated())", "17");
    check_string(ctx, "String(large.toString().includes('x'.repeat(128 * 1024)))", "true");
    check_string(ctx, "generated.toString()", "function anonymous(a\n) {\nreturn a\n}");
    check_string(ctx,
        "(() => { const ascii_42 = 1, pre\\u0066ix = 2, prefix한글 = 3;"
        "class Hidden { #secret = 4; get() { return this.#sec\\u0072et; } }"
        "return String(ascii_42 + prefix + prefix한글 + new Hidden().get()); })()",
        "10");
    check_string(ctx,
        "Error.prepareStackTrace = (_, frames) => frames.every(f => "
        "f.getFunction() === undefined && f.getThis() === undefined) ? "
        "frames[0].getFunctionName() : '';"
        "(function traced() { return new Error().stack; })()",
        "traced");
    check_string(ctx,
        "['caller','arguments'].map(key => {"
        "try { return Function.prototype[key]; } catch (e) { return e.name; }"
        "}).join(',')",
        "TypeError,TypeError");
}

int main(void)
{
    JSRuntime *rt = JS_NewRuntime();
    assert(rt);
    JSContext *first = JS_NewContext(rt);
    JSContext *second = JS_NewContext(rt);
    assert(first && second);

    const char *prefix = "globalThis.large = function large() { /* ";
    const char *suffix = " */ return 5; };";
    size_t prefix_len = strlen(prefix), pad = 128 * 1024;
    char *input = malloc(sizeof(program) + prefix_len + pad + strlen(suffix));
    assert(input);
    char *large = input + sizeof(program) - 1;
    memcpy(input, program, sizeof(program) - 1);
    memcpy(large, prefix, prefix_len);
    memset(large + prefix_len, 'x', pad);
    strcpy(large + prefix_len + pad, suffix);
    JSValue compiled = evaluate(first, input, JS_EVAL_TYPE_GLOBAL | JS_EVAL_FLAG_COMPILE_ONLY);
    free(input);

    JSMemoryUsage before, after;
    JS_ComputeMemoryUsage(rt, &before);
    mote_js_trim_idle(rt, pack_source, unpack_source);
    JS_ComputeMemoryUsage(rt, &after);
    assert(after.memory_used_size + 64 * 1024 < before.memory_used_size);

    size_t wire_len;
    uint8_t *wire = JS_WriteObject(first, &wire_len, compiled, JS_WRITE_OBJ_BYTECODE);
    assert(wire);
    JSValue restored = JS_ReadObject(second, wire, wire_len, JS_READ_OBJ_BYTECODE);
    assert(!JS_IsException(restored));
    js_free(first, wire);

    JSValue result = JS_EvalFunction(first, compiled);
    assert(!JS_IsException(result));
    JS_FreeValue(first, result);
    check_program(first);
    JS_FreeContext(first);
    JS_RunGC(rt);

    result = JS_EvalFunction(second, restored);
    assert(!JS_IsException(result));
    JS_FreeValue(second, result);
    check_program(second);
    JS_FreeValue(second, evaluate(second, "globalThis.saved = outer(); globalThis.outer = null;", JS_EVAL_TYPE_GLOBAL));
    JS_RunGC(rt);
    check_string(second, "saved.toString()", INNER);
    JS_FreeContext(second);
    JS_FreeRuntime(rt);
    return 0;
}
