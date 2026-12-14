// Benchmark only. Use Node's own V8, headers and current handle scope.
#include <algorithm>
#include <bit>
#include <cstring>
#include <string>
#include <unordered_map>
#include <vector>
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

// Validate the array and string layouts and the young allocation cursor
// against the last allocation made by V8 before attempting any direct writes.
static Word* prepare_space(Isolate* isolate, Local<String>& key, Local<Array>& pair) {
  // LinearAllocationArea is [start, top, limit] in this V8 build.
  auto area = reinterpret_cast<Word*>(reinterpret_cast<Word>(isolate) +
                                      I::kNewAllocationInfoOffset);
  key = String::NewFromUtf8(isolate, "sample", NewStringType::kNormal).ToLocalChecked();
  Local<Value> values[] = {key, key};
  pair = Array::New(isolate, values, 2);
  Word a = internal::ValueHelper::ValueAsAddress(*pair);
  Word s = internal::ValueHelper::ValueAsAddress(*key);
  if (a - internal::kHeapObjectTag + 4 * sizeof(Word) != area[1] ||
      field(a, 3) != I::IntToSmi(2) || field(field(a, 2), 1) != I::IntToSmi(2) ||
      field(field(a, 2), 2) != s || (field(s, 1) >> 32) != 6 ||
      I::GetInstanceType(s) != 0x28) // SEQ_ONE_BYTE_STRING_TYPE
    return nullptr;
  return area;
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
  Local<String> key;
  Local<Array> pair;
  Word* area = direct ? prepare_space(isolate, key, pair) : nullptr;
  if (direct && !area) return nullptr;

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

// Versions have optional fields. Cache a sample per (record kind, field mask)
// for this call only. Local handles keep samples valid across collections.
struct Record {
  std::vector<Local<String>> names;
  Local<Object> sample;
};

struct Writer {
  Isolate* isolate;
  Local<Context> context;
  uint32_t* counts;
  Word* area = nullptr;
  Local<Array> pair;
  Local<String> key;
  std::unordered_map<uint32_t, Record> records;

  Word* reserve(size_t words) const {
    if (!area) return nullptr;
    Word top = area[1];
    if (!top || top % sizeof(Word) || top < area[0] || top >= area[2] ||
        words > (area[2] - top) / sizeof(Word)) return nullptr;
    return reinterpret_cast<Word*>(top);
  }

  napi_value publish(Word* start, size_t words, size_t category) {
    area[1] += words * sizeof(Word);
    ++counts[category];
    return reinterpret_cast<napi_value>(
        RowScope::CreateHandle(isolate, reinterpret_cast<Word>(start) + internal::kHeapObjectTag));
  }
};

extern "C" napi_value write_versions(Writer*, const void*);
extern "C" bool write_ascii(Word*, const Shapes*, const char*, size_t);
extern "C" void write_array(Word*, const Shapes*, const Word*, size_t);
extern "C" void write_record(Word*, const Word*, const Word*, size_t);

static Local<Value> local(napi_value value) {
  return std::bit_cast<Local<Value>>(value);
}

template <class T> static Word address(Local<T> value) {
  return internal::ValueHelper::ValueAsAddress(*value);
}

extern "C" napi_value transfer_versions(const void* versions, bool direct, uint32_t* counts) {
  if (std::strcmp(V8::GetVersion(), "14.6.202.34-node.58") != 0) return nullptr;
  auto isolate = Isolate::GetCurrent();
  Writer writer{isolate, isolate->GetCurrentContext(), counts};
  if (direct) {
    writer.area = prepare_space(isolate, writer.key, writer.pair);
    if (!writer.area) return nullptr;
  }
  return write_versions(&writer, versions);
}

extern "C" napi_value version_string(Writer* w, const char* bytes, size_t len) {
  ++w->counts[1];
  if (w->area && len >= 2 && len <= 4096) {
    size_t words = 2 + (len + 7) / 8;
    if (auto top = w->reserve(words)) {
      auto maps = shapes(w->pair, w->key);
      if (write_ascii(top, &maps, bytes, len)) return w->publish(top, words, 0);
    }
  }
  Local<String> text;
  if (len > String::kMaxLength ||
      !String::NewFromUtf8(w->isolate, bytes, NewStringType::kNormal, len).ToLocal(&text))
    return nullptr;
  return std::bit_cast<napi_value>(text);
}

extern "C" napi_value version_number(uint32_t n) {
  return std::bit_cast<napi_value>(Integer::NewFromUnsigned(Isolate::GetCurrent(), n));
}

extern "C" napi_value version_boolean(bool value) {
  return std::bit_cast<napi_value>(Boolean::New(Isolate::GetCurrent(), value));
}

extern "C" napi_value version_array(Writer* w, const napi_value* items, size_t len) {
  ++w->counts[3];
  if (len > 128 * 1024 * 1024 || std::find(items, items + len, nullptr) != items + len)
    return nullptr;
  const size_t words = 6 + len;
  if (w->area && len > 0 && len <= 64) {
    if (auto top = w->reserve(words)) {
      Word values[64];
      for (size_t i = 0; i < len; i++) values[i] = address(local(items[i]));
      auto maps = shapes(w->pair, w->key);
      write_array(top, &maps, values, len);
      return w->publish(top, words, 2);
    }
  }
  std::vector<Local<Value>> values;
  values.reserve(len);
  for (size_t i = 0; i < len; i++) values.push_back(local(items[i]));
  return std::bit_cast<napi_value>(Array::New(w->isolate, values.data(), len));
}

// Only static field names from the Rust schema enter this template. Parse a
// null per field, then replace it with a small integer to require tagged slots.
// Fall back to the public API if V8 uses spare space or external properties.
static void prepare(Writer* w, Record& rec, uint32_t mask, const char* names, size_t len) {
  std::string json;
  if (w->area) json = "{";
  for (size_t i = 0; i < len; i++, names += std::strlen(names) + 1) {
    if (!(mask & (1u << i))) continue;
    if (w->area) {
      if (!rec.names.empty()) json += ',';
      json += '"';
      json += names;
      json += "\":null";
    }
    rec.names.push_back(String::NewFromUtf8(w->isolate, names, NewStringType::kInternalized).ToLocalChecked());
  }
  if (!w->area || rec.names.empty()) return;
  json += '}';
  Local<Value> value;
  auto source = String::NewFromUtf8(w->isolate, json.c_str()).ToLocalChecked();
  if (!JSON::Parse(w->context, source).ToLocal(&value)) return;
  auto obj = value.As<Object>();
  for (size_t i = 0; i < rec.names.size(); i++) {
    if (!obj->Set(w->context, rec.names[i], Integer::New(w->isolate, i + 1)).FromMaybe(false)) return;
  }
  auto empty = Object::New(w->isolate);
  Word a = address(obj);
  Word map = field(a, 0);
  // Map::instance_size_in_words and inobject_properties_start_in_words.
  if (I::ReadRawField<uint8_t>(map, 8) != 3 + rec.names.size() ||
      I::ReadRawField<uint8_t>(map, 9) != 3 ||
      field(a, 1) != field(address(empty), 1) || field(a, 2) != field(address(empty), 2))
    return;
  for (size_t i = 0; i < rec.names.size(); i++) {
    if (field(a, 3 + i) != I::IntToSmi(i + 1)) return;
  }
  rec.sample = obj;
}

extern "C" napi_value version_record(Writer* w, uint32_t kind, const char* names,
                                     const napi_value* fields, size_t len) {
  ++w->counts[5];
  if (len > 16) return nullptr;
  uint32_t mask = 0;
  for (size_t i = 0; i < len; i++) {
    if (fields[i]) mask |= 1u << i;
  }
  auto [it, inserted] = w->records.try_emplace((kind << 16) | mask);
  Record& rec = it->second;
  if (inserted) prepare(w, rec, mask, names, len);
  if (!rec.sample.IsEmpty()) {
    size_t words = 3 + rec.names.size();
    if (auto top = w->reserve(words)) {
      Word a = address(rec.sample);
      Word header[] = {field(a, 0), field(a, 1), field(a, 2)};
      Word values[16];
      size_t count = 0;
      for (size_t i = 0; i < len; i++) {
        if (fields[i]) values[count++] = address(local(fields[i]));
      }
      write_record(top, header, values, count);
      return w->publish(top, words, 4);
    }
  }
  auto result = Object::New(w->isolate);
  size_t pos = 0;
  for (size_t i = 0; i < len; i++) {
    if (fields[i] && !result->Set(w->context, rec.names[pos++], local(fields[i])).FromMaybe(false))
      return nullptr;
  }
  return std::bit_cast<napi_value>(result);
}

extern "C" napi_value version_map() {
  return std::bit_cast<napi_value>(Object::New(Isolate::GetCurrent()));
}

extern "C" bool version_set(napi_value map, const char* bytes, size_t len, napi_value value) {
  auto isolate = Isolate::GetCurrent();
  Local<String> key;
  if (len > String::kMaxLength ||
      !String::NewFromUtf8(isolate, bytes, NewStringType::kInternalized, len).ToLocal(&key))
    return false;
  return local(map).As<Object>()->Set(isolate->GetCurrentContext(), key, local(value)).FromMaybe(false);
}
