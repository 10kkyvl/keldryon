using System;
using System.IO;
using System.Text;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;

namespace Keldryon
{
    // Use explicit token kinds. Json.NET's ordinary conversions accept e.g. "3" as a number.
    internal static class Wire
    {
        private static readonly Encoding Utf8 = new UTF8Encoding(false, true);
        private const long Safe = 9007199254740991;

        internal static T Required<T>(T value) where T : class
            => value ?? throw new RpcException(0, "invalid_input");

        internal static JArray WriteArray<T>(T[] items, Func<T, JToken> write)
        {
            var result = new JArray();
            foreach (var item in Required(items)) result.Add(write(item));
            return result;
        }

        internal static T[] ReadArray<T>(JToken token, Func<JToken, T> read)
        {
            if (!(token is JArray array)) throw new JsonException();
            var result = new T[array.Count];
            for (int i = 0; i < array.Count; i++) result[i] = read(array[i]);
            return result;
        }

        internal static JObject Object(JToken token, int count)
            => token is JObject obj && obj.Count == count ? obj : throw new JsonException();

        internal static JToken Json(JToken token) => token ?? throw new JsonException();
        internal static long Number(JToken token)
            => token?.Type == JTokenType.Integer ? (long)token : throw new JsonException();
        internal static string String(JToken token)
            => token?.Type == JTokenType.String ? (string)token : throw new JsonException();
        internal static bool Boolean(JToken token)
            => token?.Type == JTokenType.Boolean ? (bool)token : throw new JsonException();
        internal static long? NullableNumber(JToken token)
            => token?.Type == JTokenType.Null ? (long?)null : Number(token);
        internal static string NullableString(JToken token)
            => token?.Type == JTokenType.Null ? null : String(token);

        private static void Validate(JToken token, int depth = 0)
        {
            if (depth > 96) throw new JsonException();
            switch (token.Type)
            {
                case JTokenType.Object:
                    foreach (var item in ((JObject)token).Properties()) Validate(item.Value, depth + 1);
                    break;
                case JTokenType.Array:
                    foreach (var item in token) Validate(item, depth + 1);
                    break;
                case JTokenType.Integer:
                case JTokenType.Float:
                    double n = (double)token;
                    if (double.IsNaN(n) || Math.Abs(n) > Safe) throw new JsonException();
                    break;
                case JTokenType.String:
                case JTokenType.Boolean:
                case JTokenType.Null:
                    break;
                default:
                    throw new JsonException();
            }
        }

        internal static byte[] Encode(JObject input)
        {
            try
            {
                Validate(input);
                var bytes = Utf8.GetBytes(input.ToString(Formatting.None));
                if (bytes.Length > 16384) throw new RpcException(0, "too_large");
                return bytes;
            }
            catch (Exception e) when (e is JsonException || e is EncoderFallbackException || e is OverflowException)
            {
                throw new RpcException(0, "invalid_input");
            }
        }

        internal static T Decode<T>(int status, byte[] bytes, Func<JToken, T> read)
        {
            try
            {
                using var reader = new JsonTextReader(new StringReader(Utf8.GetString(bytes)))
                {
                    DateParseHandling = DateParseHandling.None,
                    MaxDepth = 96
                };
                var obj = JObject.Load(reader, new JsonLoadSettings
                {
                    DuplicatePropertyNameHandling = DuplicatePropertyNameHandling.Error
                });
                if (reader.Read()) throw new JsonException();
                Validate(obj);
                if (status == 200) return read(obj);
                if (status >= 400 && obj.Count == 1)
                {
                    string code = String(obj["error"]);
                    switch (code)
                    {
                        case "invalid_input": case "unauthorized": case "forbidden":
                        case "admin_disabled": case "not_found": case "ticket_expired":
                        case "conflict": case "object_limit": case "too_large":
                        case "json_required": case "rate_limited": case "not_owner":
                        case "capacity_full": case "budget_exceeded": case "queue_full":
                        case "database_disabled": case "unavailable": case "region_unavailable":
                            throw new RpcException(status, code);
                    }
                }
            }
            catch (Exception e) when (e is JsonException || e is DecoderFallbackException || e is OverflowException)
            {
                // Never expose raw response fragments from the JSON parser.
            }
            throw new RpcException(status, "invalid_response");
        }
    }
}
