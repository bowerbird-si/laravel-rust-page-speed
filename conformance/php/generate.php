<?php

declare(strict_types=1);

require __DIR__ . '/vendor/autoload.php';

use Illuminate\Config\Repository;
use Illuminate\Http\Request;
use Illuminate\Http\Response;
use Symfony\Component\HttpFoundation\BinaryFileResponse;
use Symfony\Component\HttpFoundation\StreamedResponse;
use VinkiusLabs\LaravelPageSpeed\Entities\HtmlSpecs;
use VinkiusLabs\LaravelPageSpeed\Middleware\ApiETag;
use VinkiusLabs\LaravelPageSpeed\Middleware\ApiResponseCache;
use VinkiusLabs\LaravelPageSpeed\Middleware\ApiResponseCompression;
use VinkiusLabs\LaravelPageSpeed\Middleware\ApiSecurityHeaders;
use VinkiusLabs\LaravelPageSpeed\Middleware\CollapseWhitespace;
use VinkiusLabs\LaravelPageSpeed\Middleware\DeferJavascript;
use VinkiusLabs\LaravelPageSpeed\Middleware\ElideAttributes;
use VinkiusLabs\LaravelPageSpeed\Middleware\InlineCss;
use VinkiusLabs\LaravelPageSpeed\Middleware\InsertDNSPrefetch;
use VinkiusLabs\LaravelPageSpeed\Middleware\MinifyJson;
use VinkiusLabs\LaravelPageSpeed\Middleware\RemoveComments;
use VinkiusLabs\LaravelPageSpeed\Middleware\RemoveQuotes;
use VinkiusLabs\LaravelPageSpeed\Middleware\TrimUrls;
use VinkiusLabs\LaravelPageSpeed\Traits\FormatsBytes;

$GLOBALS['__conformance_config'] = new Repository([]);

if (! function_exists('env')) {
    function env(string $key, mixed $default = null): mixed
    {
        return $default;
    }
}

if (! function_exists('config')) {
    function config(array|string|null $key = null, mixed $default = null): mixed
    {
        /** @var Repository $repo */
        $repo = $GLOBALS['__conformance_config'];
        if ($key === null) {
            return $repo;
        }
        if (is_array($key)) {
            $repo->set($key);
            return null;
        }
        return $repo->get($key, $default);
    }
}

$defaultConfig = require __DIR__ . '/vendor/renatomarinho/laravel-page-speed/config/laravel-page-speed.php';

function resetConfig(array $defaultConfig, array $overrides = []): void
{
    $repo = new Repository([
        'app' => ['debug' => false],
        'laravel-page-speed' => $defaultConfig,
    ]);
    foreach ($overrides as $k => $v) {
        $repo->set($k, $v);
    }
    $GLOBALS['__conformance_config'] = $repo;
}

function resetInlineCssCounter(): void
{
    $prop = new ReflectionProperty(InlineCss::class, 'uniqueCounter');
    $prop->setValue(null, 0);
}

$casesDir = dirname(__DIR__) . '/cases';
$fixturesDir = dirname(__DIR__) . '/fixtures';
if (! is_dir($fixturesDir)) {
    mkdir($fixturesDir, 0755, true);
}

$lock = json_decode((string) file_get_contents(__DIR__ . '/composer.lock'), true, 512, JSON_THROW_ON_ERROR);
$packages = [];
foreach ($lock['packages'] as $pkg) {
    $packages[$pkg['name']] = $pkg['version'];
}
ksort($packages);

// ---------------------------------------------------------------------------
// 1. HTML transforms
// ---------------------------------------------------------------------------
$htmlInput = json_decode((string) file_get_contents($casesDir . '/html-transforms.json'), true, 512, JSON_THROW_ON_ERROR);
$htmlFixtures = [];

$middlewareMap = [
    'InlineCss' => InlineCss::class,
    'ElideAttributes' => ElideAttributes::class,
    'InsertDNSPrefetch' => InsertDNSPrefetch::class,
    'RemoveComments' => RemoveComments::class,
    'TrimUrls' => TrimUrls::class,
    'RemoveQuotes' => RemoveQuotes::class,
    'CollapseWhitespace' => CollapseWhitespace::class,
    'DeferJavascript' => DeferJavascript::class,
];

foreach ($htmlInput['cases'] as $case) {
    resetConfig($defaultConfig);
    resetInlineCssCounter();
    $cls = $middlewareMap[$case['middleware']];
    $mw = new $cls();
    $output = $mw->apply($case['html']);
    $htmlFixtures[] = [
        'id' => $case['id'],
        'middleware' => $case['middleware'],
        'input' => $case['html'],
        'output' => $output,
    ];
}

// ---------------------------------------------------------------------------
// 2. Skip rules, response guards, and specs/config defaults
// ---------------------------------------------------------------------------
$guardInput = json_decode((string) file_get_contents($casesDir . '/skip-and-guards.json'), true, 512, JSON_THROW_ON_ERROR);
$skipFixtures = [];
$sampleHtml = '<!DOCTYPE html><html><body><a href="https://example.com/a">A</a></body></html>';

foreach ($guardInput['skip_cases'] as $case) {
    $patterns = $case['patterns'] === 'default' ? $defaultConfig['skip'] : $case['patterns'];
    resetConfig($defaultConfig, [
        'laravel-page-speed.enable' => true,
        'laravel-page-speed.skip' => $patterns,
    ]);
    $mw = new TrimUrls();
    $req = Request::create('https://example.test' . $case['path'], 'GET');
    $res = new Response($sampleHtml, 200, ['Content-Type' => 'text/html; charset=UTF-8']);
    $out = $mw->handle($req, static fn () => $res);
    $processed = $out->getContent() !== $sampleHtml;
    $skipFixtures[] = [
        'id' => $case['id'],
        'path' => $case['path'],
        'patterns' => $case['patterns'],
        'skipped' => ! $processed,
    ];
}

$responseGuardFixtures = [];
foreach ($guardInput['response_guard_cases'] as $case) {
    resetConfig($defaultConfig, [
        'laravel-page-speed.enable' => $case['enable'],
        'laravel-page-speed.skip' => [],
    ]);
    $mw = new TrimUrls();
    $req = Request::create('https://example.test/page', 'GET');
    $kind = $case['kind'];
    if ($kind === 'streamed') {
        $res = new StreamedResponse(static function (): void {
            echo 'streamed';
        });
        $res->headers->set('Content-Type', $case['content_type']);
        $out = $mw->handle($req, static fn () => $res);
        $processed = ! ($out instanceof StreamedResponse);
    } elseif ($kind === 'binary') {
        $res = new BinaryFileResponse(__FILE__);
        $out = $mw->handle($req, static fn () => $res);
        $processed = ! ($out instanceof BinaryFileResponse);
    } else {
        $headers = $case['content_type'] === '' ? [] : ['Content-Type' => $case['content_type']];
        $res = new Response($sampleHtml, 200, $headers);
        $out = $mw->handle($req, static fn () => $res);
        $processed = $out->getContent() !== $sampleHtml;
    }
    $responseGuardFixtures[] = [
        'id' => $case['id'],
        'enable' => $case['enable'],
        'content_type' => $case['content_type'],
        'kind' => $kind,
        'processed' => $processed,
    ];
}

$configAndSpecs = [
    'void_elements' => HtmlSpecs::voidElements(),
    'default_config' => $defaultConfig,
];

// ---------------------------------------------------------------------------
// 3. API middlewares and utilities
// ---------------------------------------------------------------------------
$apiInput = json_decode((string) file_get_contents($casesDir . '/api-middlewares.json'), true, 512, JSON_THROW_ON_ERROR);

// MinifyJson
$minifyJsonFixtures = [];
foreach ($apiInput['minify_json_cases'] as $case) {
    resetConfig($defaultConfig, ['laravel-page-speed.skip' => []]);
    $mw = new MinifyJson();
    $req = Request::create('/api/items', 'GET');
    $res = new Response($case['body'], 200, ['Content-Type' => $case['content_type']]);
    try {
        $out = $mw->handle($req, static fn () => $res);
        $minifyJsonFixtures[] = [
            'id' => $case['id'],
            'content_type' => $case['content_type'],
            'input' => $case['body'],
            'output' => (string) $out->getContent(),
            'php_error' => null,
        ];
    } catch (\Throwable $e) {
        $minifyJsonFixtures[] = [
            'id' => $case['id'],
            'content_type' => $case['content_type'],
            'input' => $case['body'],
            'output' => null,
            'php_error' => $e->getMessage(),
        ];
    }
}

// ApiETag
$etagFixtures = [];
foreach ($apiInput['etag_cases'] as $case) {
    resetConfig($defaultConfig, [
        'laravel-page-speed.skip' => [],
        'laravel-page-speed.api.etag_algorithm' => $case['algorithm'],
        'laravel-page-speed.api.etag_max_age' => $case['max_age'],
    ]);
    $mw = new ApiETag();
    $req = Request::create('/api/users/1', $case['method']);
    if ($case['if_none_match'] === 'MATCH') {
        $probeReq = Request::create('/api/users/1', 'GET');
        $probeRes = new Response($case['body'], 200, ['Content-Type' => $case['content_type']]);
        $probeOut = $mw->handle($probeReq, static fn () => $probeRes);
        $req->headers->set('If-None-Match', (string) $probeOut->headers->get('ETag'));
    } elseif ($case['if_none_match'] !== null) {
        $req->headers->set('If-None-Match', $case['if_none_match']);
    }
    $headers = ['Content-Type' => $case['content_type']];
    if ($case['existing_etag'] !== null) {
        $headers['ETag'] = $case['existing_etag'];
    }
    $res = new Response($case['body'], $case['status'], $headers);
    $out = $mw->handle($req, static fn () => $res);
    $etagFixtures[] = [
        'id' => $case['id'],
        'method' => $case['method'],
        'status' => $case['status'],
        'content_type' => $case['content_type'],
        'body' => $case['body'],
        'algorithm' => $case['algorithm'],
        'max_age' => $case['max_age'],
        'if_none_match' => $case['if_none_match'],
        'existing_etag' => $case['existing_etag'],
        'output_status' => $out->getStatusCode(),
        'output_etag' => $out->headers->get('ETag'),
        'output_cache_control' => $out->headers->get('Cache-Control'),
        'output_content_type' => $out->headers->get('Content-Type'),
        'output_body' => (string) $out->getContent(),
    ];
}

// ApiSecurityHeaders
$securityFixtures = [];
$securityHeaderNames = [
    'X-Content-Type-Options',
    'X-Frame-Options',
    'X-XSS-Protection',
    'Referrer-Policy',
    'Strict-Transport-Security',
    'Content-Security-Policy',
    'Permissions-Policy',
];
foreach ($apiInput['security_headers_cases'] as $case) {
    resetConfig($defaultConfig, [
        'laravel-page-speed.skip' => [],
        'laravel-page-speed.api.hsts_include_subdomains' => $case['hsts_include_subdomains'],
    ]);
    $mw = new ApiSecurityHeaders();
    $req = Request::create($case['url'], 'GET');
    $headers = array_merge(['Content-Type' => $case['content_type']], $case['existing_headers']);
    $res = new Response('{"status":"ok"}', 200, $headers);
    $out = $mw->handle($req, static fn () => $res);
    $resultHeaders = [];
    foreach ($securityHeaderNames as $h) {
        if ($out->headers->has($h)) {
            $resultHeaders[$h] = $out->headers->get($h);
        }
    }
    $securityFixtures[] = [
        'id' => $case['id'],
        'url' => $case['url'],
        'content_type' => $case['content_type'],
        'existing_headers' => (object) $case['existing_headers'],
        'hsts_include_subdomains' => $case['hsts_include_subdomains'],
        'output_headers' => (object) $resultHeaders,
    ];
}

// ApiResponseCompression
$compressionFixtures = [];
foreach ($apiInput['compression_cases'] as $case) {
    resetConfig($defaultConfig, [
        'laravel-page-speed.skip' => [],
        'laravel-page-speed.api.show_compression_metrics' => $case['show_metrics'],
        'laravel-page-speed.api.skip_error_compression' => $case['skip_errors'],
    ]);
    $mw = new ApiResponseCompression();
    $items = array_fill(0, $case['repeat_count'], [
        'id' => 1,
        'name' => 'Test User',
        'description' => 'Lorem ipsum dolor sit amet consectetur adipiscing elit',
    ]);
    $json = json_encode($items, JSON_THROW_ON_ERROR);
    $req = Request::create('/api/users', 'GET');
    if ($case['accept_encoding'] !== '') {
        $req->headers->set('Accept-Encoding', $case['accept_encoding']);
    }
    $res = new Response($json, $case['status'], ['Content-Type' => $case['content_type']]);
    $out = $mw->handle($req, static fn () => $res);
    $encoding = $out->headers->get('Content-Encoding');
    $compressedBytes = (string) $out->getContent();
    $roundtripOk = $encoding === 'gzip'
        ? (gzdecode($compressedBytes) === $json)
        : ($compressedBytes === $json);
    $compressionFixtures[] = [
        'id' => $case['id'],
        'content_type' => $case['content_type'],
        'status' => $case['status'],
        'accept_encoding' => $case['accept_encoding'],
        'original_size' => strlen($json),
        'body' => $json,
        'show_metrics' => $case['show_metrics'],
        'skip_errors' => $case['skip_errors'],
        'output_encoding' => $encoding,
        'output_vary' => $out->headers->get('Vary'),
        'has_metrics_headers' => $out->headers->has('X-Original-Size') && $out->headers->has('X-Compressed-Size') && $out->headers->has('X-Compression-Savings'),
        'smaller_than_original' => $encoding !== null && strlen($compressedBytes) < strlen($json),
        'roundtrip_ok' => $roundtripOk,
    ];
}

// ApiResponseCache dynamic path tags
$cacheTagProbe = new class extends ApiResponseCache {
    public function tagsFor(Request $request): array
    {
        return $this->buildDynamicPathTags($request);
    }
};
$cacheTagFixtures = [];
foreach ($apiInput['cache_tag_cases'] as $case) {
    resetConfig($defaultConfig);
    $req = Request::create($case['path'], 'GET');
    $cacheTagFixtures[] = [
        'id' => $case['id'],
        'path' => $case['path'],
        'tags' => $cacheTagProbe->tagsFor($req),
    ];
}

// FormatsBytes
$byteFormatter = new class {
    use FormatsBytes;

    public function fmt(int $bytes): string
    {
        return $this->formatBytes($bytes);
    }
};
$formatBytesFixtures = [];
foreach ($apiInput['format_bytes_cases'] as $case) {
    $formatBytesFixtures[] = [
        'id' => $case['id'],
        'bytes' => $case['bytes'],
        'formatted' => $byteFormatter->fmt($case['bytes']),
    ];
}

function writeJson(string $path, array $data): void
{
    $json = json_encode($data, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_THROW_ON_ERROR) . "\n";
    file_put_contents($path, $json);
}

writeJson($fixturesDir . '/html-transforms.json', ['cases' => $htmlFixtures]);
writeJson($fixturesDir . '/skip-and-guards.json', [
    'skip_cases' => $skipFixtures,
    'response_guard_cases' => $responseGuardFixtures,
    'specs' => $configAndSpecs,
]);
writeJson($fixturesDir . '/api-middlewares.json', [
    'minify_json_cases' => $minifyJsonFixtures,
    'etag_cases' => $etagFixtures,
    'security_headers_cases' => $securityFixtures,
    'compression_cases' => $compressionFixtures,
    'cache_tag_cases' => $cacheTagFixtures,
    'format_bytes_cases' => $formatBytesFixtures,
]);

$htmlCount = count($htmlFixtures);
$guardCount = count($skipFixtures) + count($responseGuardFixtures) + 2; // + void_elements & default_config
$apiCount = count($minifyJsonFixtures)
    + count($etagFixtures)
    + count($securityFixtures)
    + count($compressionFixtures)
    + count($cacheTagFixtures)
    + count($formatBytesFixtures);
$totalCases = $htmlCount + $guardCount + $apiCount;

writeJson($fixturesDir . '/manifest.json', [
    'format_version' => 1,
    'generator' => 'conformance/php/generate.php',
    'php' => PHP_VERSION,
    'packages' => $packages,
    'cases' => $totalCases,
    'files' => [
        'api-middlewares.json' => $apiCount,
        'html-transforms.json' => $htmlCount,
        'skip-and-guards.json' => $guardCount,
    ],
]);

echo "Generated {$totalCases} PHP conformance fixtures.\n";
