@echo off
rem okf_builder C 예제 빌드 (Windows, MSVC x64) — 미시험
rem 1) okf_builder.def 로 가져오기 라이브러리(.lib) 를 만들고  2) 예제를 빌드
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
cd /d "%~dp0"
lib /nologo /def:..\..\include\okf_builder.def /machine:x64 /out:okf_builder.lib
cl /nologo /utf-8 /I ..\..\include example.c okf_builder.lib /Fe:example.exe
rem 실행 : copy ..\..\lib\okf_builder.dll . 한 뒤  example.exe 문서폴더 위키폴더
