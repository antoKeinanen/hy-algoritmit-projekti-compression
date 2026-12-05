import {
  Box,
  Field,
  Flex,
  Grid,
  Heading,
  Input,
  NativeSelect,
  Stack,
  Text,
  Textarea,
} from "@chakra-ui/react";
import { useMemo, useRef, useState } from "react";
import { Lz77, Lzw, type BitData, type TracedData } from "wasm";

const PARAMETERS = {
  lz77: { label: "Window size (bytes)", defaultValue: 256, min: 1, max: 65536 },
  lzw: { label: "Max code bits", defaultValue: 12, min: 9, max: 31 },
};
type Algorithm = keyof typeof PARAMETERS;

const EXAMPLES = [
  { label: "Repeated word", text: "abracadabra abracadabra" },
  {
    label: "Repeated phrase",
    text: Array(4).fill("TOBEORNOTTOBEORTOBEORNOT").join(" "),
  },
  {
    label: "Frequent letters",
    text: "the cat sat on the mat\nthe cat sat on the mat",
  },
  { label: "Text divider", text: "------------------------" },
  {
    label: "Finnish weather log",
    text: [
      "Maanantai: Aamulla satoi ja iltapäivällä oli poutaa.",
      "Tiistai: Aamulla satoi ja iltapäivällä oli poutaa.",
      "Keskiviikko: Aamulla oli poutaa ja iltapäivällä satoi.",
    ].join("\n"),
  },
];

type Span = {
  inputStart: number;
  inputEnd: number;
  outputStart: number;
  outputEnd: number;
};

const encoder = new TextEncoder();
const TOKEN_COLORS = ["blue", "teal", "purple", "orange", "pink", "green", "cyan"];

type ColoredText = { text: string; parts: { token: number; end: number }[] };

function tokenColor(token: number) {
  return TOKEN_COLORS[token % TOKEN_COLORS.length];
}

function textRuns(text: string, spans: Span[]): ColoredText[] {
  const runs: ColoredText[] = [];
  const buffer = new Uint8Array(4);
  let token = 0;
  let start = 0;

  // One character can span multiple UTF-8 bytes and therefore multiple tokens.
  for (const char of text) {
    const width = encoder.encodeInto(char, buffer).written * 8;
    const end = start + width;
    while (spans[token].inputEnd <= start) token++;

    const parts = [{ token, end: Math.min(spans[token].inputEnd, end) }];
    while (parts[parts.length - 1].end < end) {
      token++;
      parts.push({ token, end: Math.min(spans[token].inputEnd, end) });
    }

    const last = runs[runs.length - 1];
    if (parts.length === 1 && last?.parts.length === 1 && last.parts[0].token === token) {
      last.text += char;
    } else {
      runs.push({
        text: char,
        parts: parts.map((part) => ({
          token: part.token,
          end: ((part.end - start) / width) * 100,
        })),
      });
    }
    start = end;
  }
  return runs;
}

function toHex(byte: number) {
  return byte.toString(16).padStart(2, "0").toUpperCase();
}

function inputBytes(input: Uint8Array, spans: Span[]): ColoredText[] {
  let token = 0;
  return Array.from(input, (byte, index) => {
    while (spans[token].inputEnd <= index * 8) token++;
    return { text: toHex(byte), parts: [{ token, end: 100 }] };
  });
}

function outputBytes(output: Uint8Array, bitLength: number, spans: Span[]): ColoredText[] {
  let token = 0;
  return Array.from(output, (byte, index) => {
    const start = index * 8;
    let pos = start;
    const end = start + 8;
    const parts: ColoredText["parts"] = [];
    while (pos < end && pos < bitLength) {
      while (spans[token].outputEnd <= pos) token++;
      pos = Math.min(end, spans[token].outputEnd);
      parts.push({ token, end: ((pos - start) / 8) * 100 });
    }
    if (pos < end) parts.push({ token: -1, end: 100 });
    return { text: toHex(byte), parts };
  });
}

/** Copy the spans out of wasm memory and free the wasm objects */
function takeSpans(traced: TracedData): Span[] {
  return traced.spans.map((span) => {
    const plain = {
      inputStart: span.inputStart,
      inputEnd: span.inputEnd,
      outputStart: span.outputStart,
      outputEnd: span.outputEnd,
    };
    span.free();
    return plain;
  });
}

function run(algorithm: Algorithm, param: number, text: string) {
  const { label, min, max } = PARAMETERS[algorithm];
  if (!Number.isInteger(param) || param < min || param > max) {
    throw new Error(`${label} must be a whole number between ${min} and ${max}.`);
  }

  const input = encoder.encode(text);
  const codec = algorithm === "lz77" ? new Lz77(param) : new Lzw(param);
  let compressed: TracedData | undefined;
  let compressedData: BitData | undefined;

  try {
    compressed = codec.compressTraced(input);
    compressedData = compressed.output;

    return visualizeTokens(text, input, compressedData, takeSpans(compressed));
  } finally {
    codec.free();
    compressed?.free();
    compressedData?.free();
  }
}

function visualizeTokens(text: string, input: Uint8Array, output: BitData, spans: Span[]) {
  return {
    text: textRuns(text, spans),
    input: inputBytes(input, spans),
    output: outputBytes(output.bytes, output.bitLen, spans),
    outputBits: output.bitLen,
  };
}

const editorStyle = {
  h: "64",
  px: "3",
  py: "2",
  borderWidth: "1px",
  fontFamily: "mono",
  fontSize: "sm",
  lineHeight: "tall",
  whiteSpace: "pre-wrap",
  overflowWrap: "break-word",
  overflowY: "auto",
  scrollbarGutter: "stable",
} as const;

const activeStyle = "inset 0 -2px var(--chakra-colors-fg)";

function TextEditor({
  text,
  runs,
  activeToken,
  onChange,
}: {
  text: string;
  runs?: ColoredText[];
  activeToken: number | null;
  onChange: (text: string) => void;
}) {
  const mirror = useRef<HTMLDivElement>(null);
  const [composing, setComposing] = useState(false);
  const showColors = runs !== undefined && !composing;

  return (
    <Box position="relative">
      <Box
        ref={mirror}
        aria-hidden="true"
        position="absolute"
        inset="0"
        pointerEvents="none"
        borderColor="transparent"
        visibility={showColors ? "visible" : "hidden"}
        {...editorStyle}
      >
        {runs?.map(({ text, parts }, index) => {
          const color = tokenColor(parts[0].token);
          const gradient = parts.length > 1 ? textGradient(parts) : undefined;
          const active = parts.some(({ token }) => token === activeToken);
          return (
            <Box
              as="span"
              key={index}
              bg={`${color}.subtle`}
              bgImage={gradient}
              color={gradient ? "fg" : `${color}.fg`}
              boxShadow={active ? activeStyle : undefined}
            >
              {text}
            </Box>
          );
        })}
        {text.endsWith("\n") ? "\u200b" : null}
      </Box>
      <Textarea
        aria-labelledby="input-heading"
        placeholder="Type or paste text"
        position="relative"
        resize="none"
        bg="transparent"
        color={showColors ? "transparent" : "fg"}
        caretColor="fg"
        _selection={{ bg: "blue.subtle", color: "fg" }}
        value={text}
        onChange={(event) => onChange(event.target.value)}
        onCompositionStart={() => setComposing(true)}
        onCompositionEnd={() => setComposing(false)}
        onScroll={(event) => {
          if (mirror.current) mirror.current.scrollTop = event.currentTarget.scrollTop;
        }}
        {...editorStyle}
      />
    </Box>
  );
}

function textGradient(parts: ColoredText["parts"]) {
  const stops = parts.map(({ token, end }, index) => {
    const start = parts[index - 1]?.end ?? 0;
    const color = token < 0 ? "bg-muted" : `${tokenColor(token)}-subtle`;
    return `var(--chakra-colors-${color}) ${start}% ${end}%`;
  });
  return `linear-gradient(to right, ${stops.join(", ")})`;
}

function ByteView({
  bytes,
  label,
  activeToken,
  onHoverToken,
}: {
  bytes: ColoredText[];
  label: string;
  activeToken: number | null;
  onHoverToken: (token: number | null) => void;
}) {
  return (
    <Flex
      role="group"
      aria-label={label}
      h="64"
      px="3"
      py="2"
      borderWidth="1px"
      rounded="l2"
      overflowY="auto"
      wrap="wrap"
      alignContent="start"
      gap="1.5"
      fontFamily="mono"
      fontSize="sm"
      lineHeight="tall"
      onPointerLeave={() => onHoverToken(null)}
    >
      {bytes.map(({ text, parts }, index) => {
        const color = tokenColor(parts[0].token);
        const gradient = parts.length > 1 ? textGradient(parts) : undefined;
        const active = parts.some(({ token }) => token === activeToken);
        const title = parts
          .map(({ token }) => token < 0 ? "Padding" : `Token ${token + 1}`)
          .join(" / ");
        return (
          <Box
            as="span"
            key={index}
            alignSelf="center"
            bg={`${color}.subtle`}
            bgImage={gradient}
            color={gradient ? "fg" : `${color}.fg`}
            boxShadow={active ? activeStyle : undefined}
            title={title}
            onPointerMove={(event) => {
              const { left, width } = event.currentTarget.getBoundingClientRect();
              const position = ((event.clientX - left) / width) * 100;
              const part = parts.find(({ end }) => position < end);
              onHoverToken(part && part.token >= 0 ? part.token : null);
            }}
          >
            {text}
          </Box>
        );
      })}
    </Flex>
  );
}

export default function App() {
  const [algorithm, setAlgorithm] = useState<Algorithm>("lz77");
  const [param, setParam] = useState(PARAMETERS.lz77.defaultValue);
  const [text, setText] = useState(EXAMPLES[0].text);
  const [activeToken, setActiveToken] = useState<number | null>(null);
  const selectedExample = EXAMPLES.find((example) => example.text === text);
  const { label, min, max } = PARAMETERS[algorithm];

  const result = useMemo(() => {
    try {
      return run(algorithm, param, text);
    } catch (error) {
      return error instanceof Error ? error.message : String(error);
    }
  }, [algorithm, param, text]);

  const data = typeof result === "string" ? undefined : result;

  return (
    <Grid
      as="main"
      templateColumns={{ base: "minmax(0, 1fr)", md: "repeat(3, minmax(0, 1fr))" }}
      gap="5"
      p={{ base: "4", md: "6" }}
    >
      <Stack gap="3" as="section" aria-labelledby="input-heading">
        <Heading id="input-heading" size="md">Input</Heading>
        <TextEditor
          text={text}
          runs={data?.text}
          activeToken={activeToken}
          onChange={setText}
        />
        <Grid templateColumns="repeat(2, minmax(0, 1fr))" gap="2" alignItems="end">
          <Field.Root>
            <Field.Label>Algorithm</Field.Label>
            <NativeSelect.Root size="sm">
              <NativeSelect.Field
                value={algorithm}
                onChange={(event) => {
                  const next = event.target.value as Algorithm;
                  setAlgorithm(next);
                  setParam(PARAMETERS[next].defaultValue);
                }}
              >
                <option value="lz77">LZ77</option>
                <option value="lzw">LZW</option>
              </NativeSelect.Field>
              <NativeSelect.Indicator />
            </NativeSelect.Root>
          </Field.Root>
          <Field.Root invalid={!data}>
            <Field.Label>{label}</Field.Label>
            <Input
              size="sm"
              type="number"
              min={min}
              max={max}
              value={param}
              onChange={(event) => setParam(Number(event.target.value))}
            />
          </Field.Root>
        </Grid>
        <Field.Root>
          <Field.Label>Example</Field.Label>
          <NativeSelect.Root size="sm">
            <NativeSelect.Field
              value={selectedExample?.text ?? ""}
              onChange={(event) => setText(event.target.value)}
            >
              <option value="" disabled>Custom text</option>
              {EXAMPLES.map(({ label, text }) => (
                <option key={label} value={text}>{label}</option>
              ))}
            </NativeSelect.Field>
            <NativeSelect.Indicator />
          </NativeSelect.Root>
        </Field.Root>
        {typeof result === "string" && (
          <Text role="alert" fontSize="sm" color="fg.error">{result}</Text>
        )}
      </Stack>

      <Stack gap="3" as="section" aria-labelledby="bytes-heading">
        <Heading id="bytes-heading" size="md">Input bytes</Heading>
        <ByteView
          label="Input bytes in hexadecimal"
          bytes={data?.input ?? []}
          activeToken={activeToken}
          onHoverToken={setActiveToken}
        />
        <Text fontSize="sm" color="fg.muted">UTF-8 hex · {data?.input.length ?? 0} bytes</Text>
      </Stack>

      <Stack gap="3" as="section" aria-labelledby="output-heading">
        <Heading id="output-heading" size="md">Output</Heading>
        <ByteView
          label="Output bytes in hexadecimal"
          bytes={data?.output ?? []}
          activeToken={activeToken}
          onHoverToken={setActiveToken}
        />
        <Text fontSize="sm" color="fg.muted">
          Hex · {data?.output.length ?? 0} bytes ({data?.outputBits ?? 0} bits)
        </Text>
      </Stack>
    </Grid>
  );
}
