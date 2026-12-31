// Small build-only driver for GPUI 0.2.2 on MinGW without the SDK fxc CLI.
// Compile the original GPUI HLSL with the Windows D3DCompiler, emitting /Fh bytecode.
#define COBJMACROS
#include <windows.h>
#include <d3dcompiler.h>
#include <stdio.h>
int wmain(int argc, wchar_t **argv) {
    if (argc != 11 || wcscmp(argv[1],L"/T") || wcscmp(argv[3],L"/E") ||
        wcscmp(argv[5],L"/Fh") || wcscmp(argv[7],L"/Vn") || wcscmp(argv[9],L"/O3")) return 2;
    char entry[128],profile[64];
    if(!WideCharToMultiByte(CP_UTF8,0,argv[4],-1,entry,sizeof entry,NULL,NULL) ||
       !WideCharToMultiByte(CP_UTF8,0,argv[2],-1,profile,sizeof profile,NULL,NULL)) return 3;
    ID3DBlob *code=NULL, *errors=NULL;
    HRESULT hr=D3DCompileFromFile(argv[10],NULL,D3D_COMPILE_STANDARD_FILE_INCLUDE,entry,profile,
        D3DCOMPILE_OPTIMIZATION_LEVEL3,0,&code,&errors);
    if(errors) { fwrite(ID3D10Blob_GetBufferPointer(errors),1,ID3D10Blob_GetBufferSize(errors),stderr); ID3D10Blob_Release(errors); }
    if(FAILED(hr)) return 4;
    FILE *out=_wfopen(argv[6],L"w"); if(!out) return 5;
    fprintf(out,"const BYTE %ls[] = {",argv[8]);
    const BYTE *data=ID3D10Blob_GetBufferPointer(code);
    for (size_t i=0;i<ID3D10Blob_GetBufferSize(code);i++) fprintf(out,"%u,",data[i]);
    ID3D10Blob_Release(code);
    fputs("};\n",out); return fclose(out)!=0;
}
