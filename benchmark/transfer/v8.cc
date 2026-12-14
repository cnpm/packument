// Benchmark only. Use Node's own V8, headers and current handle scope.
#include <algorithm>
#include <bit>
#include <cstring>
#include <node_version.h>
#include <node_api.h>
#include <v8.h>

using namespace v8;
using I = internal::Internals;
using Word = uintptr_t;

static_assert(NODE_MAJOR_VERSION == 26 && NODE_MINOR_VERSION == 15 && NODE_PATCH_VERSION == 0);
static_assert(sizeof(Word) == 8 && std::endian::native == std::endian::little);
static_assert(I::kFixedArrayHeaderSize == 16 && I::kJSObjectHeaderSize == 24);
static_assert(I::IntToSmi(2) == (2ULL << 32) && internal::kHeapObjectTag == 1);
static_assert(I::kLinearAllocationAreaSize == 3 * sizeof(Word));

struct Row {
  const char* name;
  size_t len;
  uint32_t start, end;
};
struct Shapes {
  Word array_map, properties, fixed_map, string_map, empty_hash;
};

extern "C" size_t write_tuple(const Row*, const Shapes*, Word*, size_t);

struct RowScope : HandleScope {
  using HandleScope::CreateHandle;
};

static Word field(Word object, int index) {
  return I::ReadRawField<Word>(object, index * sizeof(Word));
}

// Derive the maps from ordinary V8 allocations in the current realm. Local
// handles survive a collection. The addresses inside Shapes do not.
static Shapes shapes(Local<Array> pair, Local<String> key) {
  Word a = internal::ValueHelper::ValueAsAddress(*pair);
  Word s = internal::ValueHelper::ValueAsAddress(*key);
  Word elements = field(a, 2);
  return {field(a, 0), field(a, 1), field(elements, 0), field(s, 0),
          field(s, 1) & UINT32_MAX};
}

extern "C" napi_value transfer_rows(const Row* rows, size_t len, bool direct,
                                    uint32_t* written) {
  // Array::New requires an exception to be pending if the callback
  // returns empty. Reject oversized values before entering that callback.
  if (std::strcmp(V8::GetVersion(), "14.6.202.34-node.58") != 0 ||
      len > 128 * 1024 * 1024 ||
      std::any_of(rows, rows + len, [](const Row& row) { return row.len > String::kMaxLength; }))
    return nullptr;
  auto isolate = Isolate::GetCurrent();
  auto context = isolate->GetCurrentContext();
  // LinearAllocationArea is [start, top, limit] in this V8 build.
  auto area = reinterpret_cast<Word*>(reinterpret_cast<Word>(isolate) +
                                     I::kNewAllocationInfoOffset);
  Local<String> key;
  Local<Array> pair;
  if (direct) {
    key = String::NewFromUtf8(isolate, "sample", NewStringType::kNormal).ToLocalChecked();
    Local<Value> values[] = {key, key};
    pair = Array::New(isolate, values, 2);
    Word a = internal::ValueHelper::ValueAsAddress(*pair);
    Word s = internal::ValueHelper::ValueAsAddress(*key);
    // Check that the allocation cursor agrees with the last allocation
    // made by V8 itself before attempting any direct writes.
    if (a - internal::kHeapObjectTag + 4 * sizeof(Word) != area[1] ||
        field(a, 3) != I::IntToSmi(2) || field(field(a, 2), 1) != I::IntToSmi(2) ||
        field(field(a, 2), 2) != s || (field(s, 1) >> 32) != 6 ||
        I::GetInstanceType(s) != 0x28) // SEQ_ONE_BYTE_STRING_TYPE
      return nullptr;
  }

  // V8 owns the outer backing store and publishes each new row with its
  // regular write barrier. Never store a raw pointer across a GC.
  auto next = [&]() -> MaybeLocal<Value> {
    const auto& row = *rows++;
    if (direct) {
      Word top = area[1];
      if (top && area[0] <= top && top < area[2] && top % 8 == 0) {
        auto maps = shapes(pair, key);
        size_t bytes = write_tuple(&row, &maps, reinterpret_cast<Word*>(top), area[2] - top);
        if (bytes) {
          area[1] = top + bytes;
          ++*written;
          auto slot = RowScope::CreateHandle(isolate, top + internal::kHeapObjectTag);
          return std::bit_cast<Local<Value>>(slot);
        }
      }
    }
    // Public V8 control and slow path. A normal allocation also lets V8
    // refill its allocation area or collect when it runs out of space.
    Local<String> name;
    if (!String::NewFromUtf8(isolate, row.name, NewStringType::kNormal, row.len).ToLocal(&name))
      return {};
    Local<Value> range[] = {Integer::NewFromUnsigned(isolate, row.start),
                            Integer::NewFromUnsigned(isolate, row.end)};
    Local<Value> entry[] = {name, Array::New(isolate, range, 2)};
    return Array::New(isolate, entry, 2);
  };
  Local<Array> result;
  if (!Array::New(context, len, next).ToLocal(&result)) return nullptr;
  return std::bit_cast<napi_value>(result);
}
